// src/ui/help.rs
//
// Contextual Parameter Reference & Quick Guide for AuTHRity Model Studio.
// Provides a single reusable `?` button helper for card headers across Configuration,
// Optimization, and Simulation, plus a non-blocking, draggable, scrollable floating
// reference window with practical APC explanations of every user-exposed parameter.

use crate::theme::{bold_font, ThemeTokens};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HelpTopic {
    MasterRga,
    ConvolutedCase,
    ConfigMetadataWatchdog,
    ConfigHorizonsTuning,
    ConfigMvs,
    ConfigDvs,
    ConfigCvs,
    OptObjectives,
    OptLpCostCalc,
    OptPriorityLadder,
    OptSteadyStateSim,
    SimControlsAndTrends,
    SimInputs,
    SimOutputs,
    CalcsOverview,
    CalcsExamples,
}

#[derive(Clone, Copy)]
struct ParamDoc {
    name: &'static str,
    summary: &'static str,
    tip: Option<&'static str>,
}

#[derive(Clone, Copy)]
struct HelpSection {
    heading: &'static str,
    params: &'static [ParamDoc],
}

struct TopicSpec {
    title: &'static str,
    subtitle: &'static str,
    workspace: &'static str,
    sections: &'static [HelpSection],
}

fn active_topic_id() -> egui::Id {
    egui::Id::unique("authrity_contextual_help_topic")
}

/// Get the currently open help topic (if any).
pub fn current_topic(ctx: &egui::Context) -> Option<HelpTopic> {
    ctx.data(|d| d.get_temp::<Option<HelpTopic>>(active_topic_id()).unwrap_or(None))
}

/// Toggle a help topic open or closed (clicking another card's `?` smoothly switches topics).
pub fn toggle_topic(ctx: &egui::Context, topic: HelpTopic) {
    ctx.data_mut(|d| {
        let cur = d.get_temp::<Option<HelpTopic>>(active_topic_id()).unwrap_or(None);
        let next = if cur == Some(topic) { None } else { Some(topic) };
        d.insert_temp(active_topic_id(), next);
    });
}

/// Render the top-right `?` icon button for any card header.
pub fn card_help_button(
    ui: &mut egui::Ui,
    topic: HelpTopic,
    tokens: &ThemeTokens,
    accent: Color32,
) {
    let is_open = current_topic(ui.ctx()) == Some(topic);
    let spec = topic_spec(topic);
    let tip = format!("Parameter Guide: {}", spec.title);
    if tokens.help_icon_button(ui, is_open, accent, &tip).clicked() {
        toggle_topic(ui.ctx(), topic);
    }
}

/// Render the floating contextual parameter reference window if a topic is currently active.
pub fn show_popup_if_open(ctx: &egui::Context, tokens: &ThemeTokens) {
    let Some(topic) = current_topic(ctx) else {
        return;
    };
    let spec = topic_spec(topic);
    let mut open = true;
    let mut switch_to: Option<HelpTopic> = None;

    let screen = ctx.content_rect();
    let default_w = 580.0_f32.min((screen.width() - 40.0).max(420.0));
    let default_h = (screen.height() * 0.55).clamp(420.0, (screen.height() - 100.0).max(420.0));
    let default_x = (screen.right() - default_w - 28.0).max(screen.left() + 20.0);
    let default_y = (screen.top() + 84.0).min(screen.bottom() - default_h - 20.0).max(screen.top() + 40.0);

    egui::Window::new(format!("Parameter Guide — {}", spec.title))
        .id(egui::Id::unique("authrity_param_help_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(egui::vec2(default_w, default_h))
        .min_size(egui::vec2(420.0, 260.0))
        .default_pos(egui::pos2(default_x, default_y))
        .show(ctx, |ui| {
            // Workspace badge + subtitle
            ui.horizontal_wrapped(|ui| {
                let fill = Color32::from_rgba_unmultiplied(
                    tokens.info.r(),
                    tokens.info.g(),
                    tokens.info.b(),
                    34,
                );
                egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, tokens.info))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(spec.workspace)
                                .size(10.0)
                                .strong()
                                .color(tokens.info),
                        );
                    });
                ui.label(
                    RichText::new(spec.subtitle)
                        .size(11.5)
                        .color(tokens.text_secondary),
                );
            });

            ui.add_space(6.0);

            // Quick sibling topic switcher within the same workspace
            let siblings = workspace_siblings(topic);
            if siblings.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for &(t, short_lbl) in siblings {
                        let sel = t == topic;
                        if ui.selectable_label(sel, RichText::new(short_lbl).small()).clicked() {
                            switch_to = Some(t);
                        }
                    }
                });
                ui.add_space(4.0);
            }

            ui.separator();
            ui.add_space(4.0);

            let scroll_h = ui.available_height().max(140.0);
            egui::ScrollArea::vertical()
                .id_salt(("help_scroll", topic))
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let inner_w = (ui.available_width() - 24.0).max(200.0);
                    for (s_idx, section) in spec.sections.iter().enumerate() {
                        if s_idx > 0 {
                            ui.add_space(8.0);
                        }
                        if !section.heading.is_empty() {
                            tokens.section_micro_label(ui, section.heading, tokens.accent_master);
                            ui.add_space(4.0);
                        }
                        for p in section.params {
                            egui::Frame::new()
                                .fill(tokens.card_header_bg)
                                .stroke(Stroke::new(1.0_f32, tokens.border_subtle))
                                .corner_radius(CornerRadius::same(tokens.radius_sm))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_width(inner_w);
                                    ui.label(
                                        RichText::new(p.name)
                                            .font(bold_font(12.2))
                                            .color(tokens.text_primary),
                                    );
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(p.summary)
                                            .size(11.5)
                                            .color(tokens.text_secondary),
                                    );
                                    if let Some(tip) = p.tip {
                                        ui.add_space(3.0);
                                        ui.label(
                                            RichText::new(format!("Rule of thumb: {}", tip))
                                                .size(11.0)
                                                .italics()
                                                .color(tokens.teal),
                                        );
                                    }
                                });
                            ui.add_space(5.0);
                        }
                    }
                });
        });

    if !open {
        ctx.data_mut(|d| d.insert_temp::<Option<HelpTopic>>(active_topic_id(), None));
    } else if let Some(next) = switch_to {
        ctx.data_mut(|d| d.insert_temp::<Option<HelpTopic>>(active_topic_id(), Some(next)));
    }
}

fn workspace_siblings(topic: HelpTopic) -> &'static [(HelpTopic, &'static str)] {
    match topic {
        HelpTopic::MasterRga | HelpTopic::ConvolutedCase => &[],
        HelpTopic::ConfigMetadataWatchdog
        | HelpTopic::ConfigHorizonsTuning
        | HelpTopic::ConfigMvs
        | HelpTopic::ConfigDvs
        | HelpTopic::ConfigCvs => &[
            (HelpTopic::ConfigMetadataWatchdog, "Watchdog"),
            (HelpTopic::ConfigHorizonsTuning, "Horizons & Solver"),
            (HelpTopic::ConfigMvs, "MVs"),
            (HelpTopic::ConfigDvs, "DVs"),
            (HelpTopic::ConfigCvs, "CVs"),
        ],
        HelpTopic::OptObjectives
        | HelpTopic::OptLpCostCalc
        | HelpTopic::OptPriorityLadder
        | HelpTopic::OptSteadyStateSim => &[
            (HelpTopic::OptObjectives, "Objectives"),
            (HelpTopic::OptLpCostCalc, "LP Cost Calc"),
            (HelpTopic::OptPriorityLadder, "Priority Ladder"),
            (HelpTopic::OptSteadyStateSim, "SS Simulator"),
        ],
        HelpTopic::SimControlsAndTrends | HelpTopic::SimInputs | HelpTopic::SimOutputs => &[
            (HelpTopic::SimControlsAndTrends, "Controls & Trends"),
            (HelpTopic::SimInputs, "Inputs (MVs/DVs)"),
            (HelpTopic::SimOutputs, "Outputs (CVs)"),
        ],
        HelpTopic::CalcsOverview | HelpTopic::CalcsExamples => &[
            (HelpTopic::CalcsOverview, "Overview & Targets"),
            (HelpTopic::CalcsExamples, "Syntax & Plant Examples"),
        ],
    }
}

fn topic_spec(topic: HelpTopic) -> TopicSpec {
    match topic {
        HelpTopic::ConvolutedCase => TopicSpec {
            title: "Convoluted Models (Cascade & Linear Synthesis)",
            subtitle: "Synthesize step-response curves from existing Master or Case curves without re-running plant step tests.",
            workspace: "CASES",
            sections: &[
                HelpSection {
                    heading: "Synthesis Operations",
                    params: &[
                        ParamDoc {
                            name: "Convolve (A -> B * B -> C)",
                            summary: "Discrete cascade convolution S_AC[k] = scale * Σ ΔS_AB[j] · S_BC[k − j]. Combines an upstream step curve (Input A -> Intermediate B) with a downstream curve (Intermediate B -> Output C). Steady-state gains multiply (K_AC = scale · K_AB · K_BC) and deadtimes add (θ_AC = θ_AB + θ_BC).",
                            tip: Some("Use Quick Cascade Chain to synthesize all MVs -> Intermediate B -> Output C in one click. Leave Scale = 1.0 unless B has different engineering units between the two curves."),
                        },
                        ParamDoc {
                            name: "Linear Combine (a·S1 + b·S2)",
                            summary: "Pointwise weighted sum or difference of two step curves: S_out[k] = a·S1[k] + b·S2[k]. Useful for differential outputs (e.g. ΔT = 1·S_top − 1·S_btm), mass balances, or blending two candidate models (0.5·S1 + 0.5·S2).",
                            tip: Some("Set b = 0 (or leave Source B blank) to create a pure scaled copy of Source A."),
                        },
                    ],
                },
                HelpSection {
                    heading: "Validation & Promotion",
                    params: &[
                        ParamDoc {
                            name: "Validation Dataset & Predict Tab",
                            summary: "Selecting a Dataset lets Synthesize simulate the convoluted curves on real plant data (applying dataset Exclude/Include slices) and display R², RMSE, and time-series overlay in the Predict tab before promoting.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Promote -> Master",
                            summary: "Commits the synthesized curve into the Master Model as a normal step-response curve (auto-resampled to Master Ts/P, respecting cell locks, with provenance logged in the cell). Zero extra runtime complexity in apc_engine.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::MasterRga => TopicSpec {
            title: "RGA Gain Matrix & Conditioning Workbench",
            subtitle: "Visual 2×2 collinearity hotspot map, interactive gain sandbox, and physical move sanity check.",
            workspace: "MASTER MODEL",
            sections: &[
                HelpSection {
                    heading: "Reading the Visual Gain Matrix",
                    params: &[
                        ParamDoc {
                            name: "RGA Tolerance (default 7.0)",
                            summary: "Maximum acceptable |RGA| across every connected 2×2 (MV1, MV2) × (CV1, CV2) sub-matrix. Any 2×2 pair where |λ11| or |1 − λ11| exceeds Tolerance is flagged as a collinearity violation.",
                            tip: Some("7.0–10.0 is a practical industrial threshold; pairs above 15–20 are very sensitive to small gain-ratio errors."),
                        },
                        ParamDoc {
                            name: "Problem Heat-Map & 'N prob' Badges",
                            summary: "Cells are shaded amber or red according to how many violating 2×2 pairs they participate in. Click a cell's 'N prob' badge to filter the violations list to just the pairs involving that gain.",
                            tip: Some("Start with the darkest red cell (highest problem count) — nudging one noisy gain often resolves multiple 2×2 violations at once."),
                        },
                        ParamDoc {
                            name: "Sandbox Gain Tweaks & %Δ Gain",
                            summary: "Typing a new gain directly inside the Gain Matrix tests conditioning live without modifying your Master Model yet. The %Δ badge tracks percentage change from the current Master gain (turns amber above ±15%).",
                            tip: Some("Keep gain adjustments small and physically justified (typically within ±10–15% of identification uncertainty). Clicking 'Apply Tweaks to Master' appends a non-destructive GainScale op in Curve Workbench so your base curves remain untouched."),
                        },
                        ParamDoc {
                            name: "Exclude Integrating (Ramp) CVs",
                            summary: "Excludes integrating level CVs from steady-state 2×2 quality RGA sweeps (recommended, since levels represent mass balance rather than steady-state self-regulating gains).",
                            tip: None,
                        },
                    ],
                },
                HelpSection {
                    heading: "2×2 Inspector & Physical Move Sanity Check",
                    params: &[
                        ParamDoc {
                            name: "Gain Ratios & Determinant (ad − bc)",
                            summary: "A 2×2 block blows up when K11/K12 ≈ K21/K22 (both MVs push the two CVs in nearly the same ratio, making det ≈ 0). Flipping the sign of det flips the required MV move directions!",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Physical Move Test",
                            summary: "Solves the exact 2×2 inverse Δu = G⁻¹·[Δy1, 0] to move CV1 by +10% of its span while holding CV2 constant. Huge opposing MV moves (many times Typical Move) visually prove why a collinear pair will make DMC fight itself.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::ConfigMetadataWatchdog => TopicSpec {
            title: "Model Metadata & Watchdog Health",
            subtitle: "Controller identity and automatic online safety interlocks.",
            workspace: "CONFIGURATION",
            sections: &[HelpSection {
                heading: "Identity & Safety Watchdog",
                params: &[
                    ParamDoc {
                        name: "Controller Name & Description",
                        summary: "Unique identifier for this APC controller, used as the default prefix for system OPC UA tags (Heartbeat, OperatingMode, WhyOff) and exported JSON/YAML files. Description is shown in the HMI and Deployment contract.",
                        tip: Some("Keep Controller Name short and tag-safe (letters, digits, underscores) so DCS OPC UA client bindings stay clean."),
                    },
                    ParamDoc {
                        name: "HB (Heartbeat Period, sec)",
                        summary: "Interval at which the APC engine increments its rolling OPC UA Heartbeat watchdog counter. If the counter stops toggling, the DCS detects a communication or engine stall and safely drops MVs out of Remote Cascade (RCAS).",
                        tip: Some("Typically set to 10s–30s; DCS timeout should be at least 3× the heartbeat period."),
                    },
                    ParamDoc {
                        name: "Fail (Max Consecutive Solver Failures)",
                        summary: "Maximum number of consecutive LP/QP solver failures allowed before the engine automatically sheds the controller to OFF and publishes a WhyOff reason. Prevents holding stale moves if a numerical or configuration fault persists.",
                        tip: Some("3 scans is standard — tolerates a single transient hiccup without nuisance trips."),
                    },
                    ParamDoc {
                        name: "Miss (Max Missed Scan Cycles)",
                        summary: "Maximum number of consecutive missed execution cycles (e.g. due to OPC UA timeout or host overload) before the controller automatically sheds to OFF. Ensures the controller never acts on outdated plant data.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "MinCV / MinMV (Minimum Good Variables)",
                        summary: "Minimum number of good-quality CVs and active RCAS MVs required to remain in Active Control. If instrument faults or operator mode changes drop good counts below these thresholds, the controller sheds cleanly to OFF.",
                        tip: Some("Set MinMV = 1 to allow partial-matrix control when operators take individual loops to Auto, or higher if all MVs must run together."),
                    },
                ],
            }],
        },

        HelpTopic::ConfigHorizonsTuning => TopicSpec {
            title: "Horizons & Solver Tuning",
            subtitle: "Execution cadence, prediction/control horizons, move blocking, and master robustness.",
            workspace: "CONFIGURATION",
            sections: &[HelpSection {
                heading: "Timing & Horizons",
                params: &[
                    ParamDoc {
                        name: "Sample Time (Ts, sec)",
                        summary: "How often the controller reads OPC UA measurements, solves Stage-1 + Stage-2, and writes MV setpoints. Changing Sample Time automatically resamples all Master Model step-response curves onto the new time grid.",
                        tip: Some("Use 60s for distillation columns and heaters; 10s–30s only for fast compressors or pressure units."),
                    },
                    ParamDoc {
                        name: "Master TTSS (Time to Steady State, min)",
                        summary: "Total time length of every step-response curve in the Master Model, equal to P × Ts / 60. Editing Master TTSS automatically extends or truncates all curves cleanly (flat hold for self-regulating CVs, linear slope continuation for integrating ramps).",
                        tip: Some("Choose TTSS long enough for your slowest quality or tray temperature to settle (~95%+ of steady state), typically 120–180 min for towers."),
                    },
                    ParamDoc {
                        name: "Pred Horizon (P, scans)",
                        summary: "Number of future scans predicted by the dynamic model (P = TTSS × 60 / Ts). Every CV prediction trajectory and soft constraint is evaluated across these P scans.",
                        tip: Some("Normally edited indirectly via Sample Time and Master TTSS; 60–180 scans is typical."),
                    },
                    ParamDoc {
                        name: "Control Horizon (M)",
                        summary: "Number of future MV move degrees of freedom solved by the Stage-2 QP. Higher M gives the optimizer more freedom to shape the trajectory at the cost of a larger QP matrix.",
                        tip: Some("With Move Blocking enabled, M = 20–30 gives smooth settling across the horizon at fast solve times."),
                    },
                    ParamDoc {
                        name: "Move Blocking",
                        summary: "Spaces the M planned moves with increasing intervals across ~75% of the prediction horizon P (first 3 scans exact 1-scan steps, then smoothly widening blocks toward steady state). When unchecked, all M moves are equally spaced 1-scan steps starting at t = 0.",
                        tip: Some("Keep Move Blocking ON (default): it delivers the smooth steady-state settling of dense M = 100 at ~3× faster solve time."),
                    },
                ],
            },
            HelpSection {
                heading: "Master Detuning & Clarabel QP Settings",
                params: &[
                    ParamDoc {
                        name: "Robustness (0.0 – 10.0)",
                        summary: "Master dynamic detuning dial (0.0 = nominal, 10.0 = conservative). Raising Robustness multiplies all MV move-suppression weights R by 10^(0.2 × Rob) and damps prediction-error feedback to calm oscillations or survive plant-model mismatch, without ever changing the Stage-1 steady-state economic optimum.",
                        tip: Some("Start at 0.0 during offline tuning; raise to 1.5–3.0 during plant commissioning if moves feel too lively."),
                    },
                    ParamDoc {
                        name: "Solver Tol & Max Iter",
                        summary: "Convergence tolerance (duality gap & feasibility) and iteration cap passed to the Clarabel interior-point solver. Tighter tolerances improve numeric precision slightly at the cost of a few extra iterations.",
                        tip: Some("Defaults of 1e-5 and 100 iterations are fast and accurate for nearly all industrial controllers."),
                    },
                ],
            }],
        },

        HelpTopic::ConfigMvs => TopicSpec {
            title: "Manipulated Variables (MVs — Inputs)",
            subtitle: "Independent DCS setpoints moved by APC in native Remote Cascade (RCAS).",
            workspace: "CONFIGURATION",
            sections: &[
                HelpSection {
                    heading: "Identity & Economics",
                    params: &[
                        ParamDoc {
                            name: "Tag & Units",
                            summary: "MV tag name (also used as the default OPC UA base node name) and engineering units. Renaming a tag automatically propagates to Deployment IO overrides.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Opt Type (Min Cost / Min Move / Target)",
                            summary: "Selects how Stage-1 LP/QP uses leftover degrees of freedom for this MV after all active CV limits are satisfied. Min Cost drives the MV economically using LP Cost; Min Move keeps the MV near its current value unless needed to protect a CV; Target pulls the MV gently toward an Ideal Resting Value (configured in Optimization → Objectives).",
                            tip: Some("Use Min Cost for economic utility, feed, or product MVs and Min Move for secondary trim handles."),
                        },
                        ParamDoc {
                            name: "LP Cost",
                            summary: "Linear steady-state economic cost per unit MV (active in Min Cost mode). Negative values maximize the MV (e.g. profitable feed), positive values minimize it (e.g. utility or steam consumption), and 0 means neutral.",
                            tip: Some("Only relative magnitudes matter — scaling all LP Costs by 10× gives the exact same steady-state optimum."),
                        },
                    ],
                },
                HelpSection {
                    heading: "Dynamic Move Tuning & Execution Guards",
                    params: &[
                        ParamDoc {
                            name: "R-Wt (Move Suppression Factor, R)",
                            summary: "Quadratic penalty on per-scan MV changes (R · Δu²). Larger R makes this MV move more slowly and smoothly; smaller R makes it respond more aggressively to CV errors and disturbances.",
                            tip: Some("Scale R roughly inversely to the square of an MV's typical move size — fast valves/pressures usually need higher relative R than slow flows."),
                        },
                        ParamDoc {
                            name: "MaxUp & MaxDn (Asymmetric Max Move per Scan)",
                            summary: "Hard maximum upward (+MaxUp) and downward (−MaxDn) change allowed per scan. Editing MaxUp keeps MaxDn symmetric until you explicitly enter a different MaxDn — useful when you want slow cautious increases (e.g. heat input) but fast emergency cutbacks.",
                            tip: Some("Never use tiny MaxMove as your primary tuning knob — tune smooth behavior with R-Wt and use MaxUp/MaxDn as physical safety speed limits."),
                        },
                        ParamDoc {
                            name: "SS Max (Steady-State Max Move)",
                            summary: "Maximum total steady-state travel allowed from the current MV position inside a single Stage-1 optimization (0 = unlimited inside [Low, High]). Prevents Stage 1 from requesting an unrealistically distant target in one jump.",
                            tip: Some("Set to 0 (off) unless you want to restrict how far an MV can drift from its starting operating point."),
                        },
                        ParamDoc {
                            name: "MinMove (Minimum Move Deadband)",
                            summary: "Suppresses tiny planned moves smaller than MinMove (sets Δu = 0). Eliminates unnecessary valve dither and DCS setpoint chatter caused by minor measurement noise.",
                            tip: Some("Set to ~0.05–0.1% of valve span or 0 (off) if the regulatory PID already filters small steps."),
                        },
                        ParamDoc {
                            name: "PV-SP Tol (Anti-Windup Tracking Tolerance)",
                            summary: "Maximum allowed mismatch between MV PV and SP before directional anti-windup engages (0 = off). If SP > PV + tol (or valve OP ≥ 99.5%), only upward moves are clamped while downward recovery stays free; the reverse applies on low saturation.",
                            tip: Some("Set to 2–3× normal PID tracking error so stuck or saturated downstream valves never cause controller windup."),
                        },
                    ],
                },
                HelpSection {
                    heading: "Limits & Instrument Validity",
                    params: &[
                        ParamDoc {
                            name: "LL / Low / High / HH",
                            summary: "Engineering hard limits (LL, HH) and normal operator operating limits (Low, High). The controller enforces [Low, High] directly; operators adjust Low/High online clamped inside [LL, HH].",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Valid Lo / Valid Hi",
                            summary: "Optional sensor bad-value range clamps. If the live OPC UA reading falls outside [Valid Lo, Valid Hi], the engine marks the MV measurement bad and freezes/sheds it safely.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::ConfigDvs => TopicSpec {
            title: "Disturbance Variables (DVs — Feedforward)",
            subtitle: "Measured upstream variables that the controller cannot move, used for proactive feedforward.",
            workspace: "CONFIGURATION",
            sections: &[HelpSection {
                heading: "Feedforward Configuration",
                params: &[
                    ParamDoc {
                        name: "Tag, Description & Units",
                        summary: "DV tag identifier (default OPC UA base node name), human-readable description, and engineering units. Measured changes ΔDV are convolved immediately through the DV→CV step curves before the upset hits the CVs.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "TypMove (Typical Move)",
                        summary: "Representative change size for this DV in engineering units, used in Master Model step-curve scaling and Scaled RGA / Gain diagnostics.",
                        tip: Some("Set to a realistic step disturbance size (e.g. 5–10% of normal feed flow)."),
                    },
                    ParamDoc {
                        name: "Low / High",
                        summary: "Expected operating range for display scaling, simulator defaults, and OPC UA limit nodes. Unlike MVs, DVs are not manipulated by the solver.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Valid Lo / Valid Hi",
                        summary: "Optional instrument validity range. If a live DV sensor reading goes outside [Valid Lo, Valid Hi], the engine ignores the corrupted spike so bad transmitter data never triggers wild feedforward MV kicks.",
                        tip: Some("Always enable validity bounds on critical feed flow or temperature DVs before online commissioning."),
                    },
                ],
            }],
        },

        HelpTopic::ConfigCvs => TopicSpec {
            title: "Controlled Variables (CVs — Outputs)",
            subtitle: "Dependent process limits, qualities, levels, and disturbance observer settings.",
            workspace: "CONFIGURATION",
            sections: &[
                HelpSection {
                    heading: "Sub-Tab 1: Limits & Tuning (Ranks, ECE & Bounds)",
                    params: &[
                        ParamDoc {
                            name: "Rk Hi / Rk Lo (Split Priority Ranks)",
                            summary: "Constraint shedding priority for Upper (Rk Hi) and Lower (Rk Lo) limits independently. Rank 1 is highest priority (protected first); higher numbers shed first when limits conflict. Leave blank or type 'off' (9999) to disable a limit side (making a CV one-sided or Indication-only).",
                            tip: Some("Use Rank 1–5 for safety/equipment/levels, 10–20 for valves & ΔP, and 30–50 for product qualities."),
                        },
                        ParamDoc {
                            name: "SS Hi / SS Lo (Steady-State Equal Concern Error)",
                            summary: "Equal Concern Error in engineering units used by Stage-1 LP/QP when two limits of the SAME rank conflict. A CV with SS ECE = 0.1 has 10× higher priority per EU than one with SS ECE = 1.0 (violations are balanced in units of violation / ECE). Type 'off' to disable that steady-state limit side.",
                            tip: Some("Think of ECE as: 'How many engineering units of violation on this CV hurts equally to 1 ECE on another same-rank CV?'"),
                        },
                        ParamDoc {
                            name: "Dyn Hi / Dyn Lo (Dynamic Equal Concern Error)",
                            summary: "Equal Concern Error used by the Stage-2 Dynamic QP to weight dynamic limit violations and setpoint tracking (sole owner of dynamic CV weighting — legacy CV Weight is retired). Smaller Dyn ECE drives faster, tighter correction; larger Dyn ECE lets the CV float more gently while prioritizing tighter CVs.",
                            tip: Some("Set Dyn ECE tighter on fast safety/quality limits and looser on noisy valves or slow non-critical indicators."),
                        },
                        ParamDoc {
                            name: "LL / Low / High / HH",
                            summary: "Engineering bounds (LL, HH) and active operator limits (Low, High). Setting Low < High creates a Zone (free inside the band, constrained outside); setting Low == High creates a Setpoint CV.",
                            tip: Some("Prefer Zones over tight Setpoints wherever possible — extra degrees of freedom let Stage 1 optimize energy and throughput."),
                        },
                    ],
                },
                HelpSection {
                    heading: "Sub-Tab 2: Observer, Ramps, Analyzers & Validity",
                    params: &[
                        ParamDoc {
                            name: "Stability (Stable vs. Integrating)",
                            summary: "Marks whether a CV self-regulates to a steady state (Stable) or ramps continuously on an imbalance (Integrating, e.g. a vessel or drum level). Integrating CVs automatically use Stage-1 zero-slope mass balance and the dual-integrator ramp observer.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Observer (Output Step / Input Kalman / Ramp Kalman)",
                            summary: "Chooses how prediction error e(k) updates the open-loop prediction. Output Step (classic default) adds a flat bias; Input Kalman (2-state DARE Kalman filter) infers unmeasured upstream load steps and curves predictions ahead of process lag; Ramp Kalman tracks persistent unmeasured drifts with bounded steady-state projection.",
                            tip: Some("Keep fast pressures, valves, and temperatures on Output Step; try Input Kalman on slow quality CVs hit by unmeasured feed upsets."),
                        },
                        ParamDoc {
                            name: "Dist τ (Disturbance Lag Time Constant, min)",
                            summary: "Time constant used by Input Kalman and Ramp Kalman observers (0m = Auto, estimated directly from the CV's dominant step-response lag). Shorter τ reacts faster; longer τ projects further across slow dynamics.",
                            tip: Some("Leave at 0m (Auto) unless you specifically know the upstream disturbance is much faster or slower than the MV response."),
                        },
                        ParamDoc {
                            name: "Delay (Deadtime-Compensated Analyzer Lag, min)",
                            summary: "Measurement sample-transport or lab turnaround delay (0m = none). When > 0, the observer compares arriving readings against the model's historical prediction from (t − Delay) so moves already in transit are not double-counted.",
                            tip: Some("IMPORTANT: Leave at 0m if the analyzer deadtime is already baked into your MV/CV step curves! Use > 0 only for unshifted models or late lab samples."),
                        },
                        ParamDoc {
                            name: "P_start (Prediction Start Window, min)",
                            summary: "Initial window of the Stage-2 horizon where CV soft constraints and tracking weights are skipped (0m = Auto, skips only pure zero-gain deadtime). Setting P_start > 0 lets Stage 2 ignore unavoidable initial inverse-response dips (e.g. boiler shrink-and-swell).",
                            tip: Some("Leave at 0m (Auto) for normal curves; set to the dip duration (e.g. 3–5m) only for inverse-response CVs."),
                        },
                        ParamDoc {
                            name: "Transform (None / PWL / Log)",
                            summary: "Monotonic nonlinear mapping applied between raw engineering units (EU) and linear DMC space (Xf). Piecewise Linear (PWL) linearizes nonlinear valves or trays; Log(y + offset) linearizes exponential trace-impurity compositions.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Ramp Hor, Max Imbal & Ramp Rot (Integrating CVs)",
                            summary: "Ramp Hor (min) sets how gently Stage 1 asks an out-of-range level to return to [Low, High]; Max Imbal caps that corrective ramp rate (0 = unconstrained); Ramp Rot scales the integrating slope gain (default 1.0).",
                            tip: Some("Use a generous Ramp Hor (30–60 min) on surge drums so the level absorbs disturbances smoothly instead of kicking downstream flows."),
                        },
                        ParamDoc {
                            name: "Intermittent (Lab/GC) & Timeout",
                            summary: "For discrete GC or lab analyzers that hold a flat reading between updates. Bias updates only when the PV actually changes; if no fresh reading arrives within Timeout (min), bias holds frozen so stale values never corrupt predictions.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Bias Flt (Observer Innovation Gain, 0.01 – 1.0)",
                            summary: "First-order feedback gain Kf applied to prediction errors (1.0 = full deadbeat trust, 0.2–0.5 = filtered). Lower values reject sensor noise and stabilize loops with gain mismatch at the cost of slower unmeasured-disturbance recovery.",
                            tip: Some("0.5 is a great balanced starting point; lower to 0.2–0.3 on noisy analyzers or high-RGA loops."),
                        },
                        ParamDoc {
                            name: "Valid Lo / Valid Hi",
                            summary: "Optional sensor bad-value range clamps. If live PV leaves [Valid Lo, Valid Hi], the CV is marked BadQuality and dropped from control until the instrument recovers.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::OptObjectives => TopicSpec {
            title: "Stage-1 Optimization Objectives",
            subtitle: "Steady-state economic direction, Ideal Resting Values (IRVs), and steady-state travel limits.",
            workspace: "OPTIMIZATION",
            sections: &[
                HelpSection {
                    heading: "MV Optimization Objectives",
                    params: &[
                        ParamDoc {
                            name: "Opt Type (Min Cost / Min Move / Target)",
                            summary: "Defines the Stage-1 steady-state goal for each MV once CV constraints are met. Min Cost optimizes linear LP Cost; Min Move minimizes steady-state movement (Δu_ss²); Target tracks an explicit Ideal Target (Ideal Resting Value).",
                            tip: None,
                        },
                        ParamDoc {
                            name: "LP Cost",
                            summary: "Linear economic cost per unit MV (active in Min Cost mode). Negative maximizes the MV; positive minimizes it. Stage 1 pushes economic MVs until CV limits or MV bounds stop them.",
                            tip: Some("Always verify resulting moves in the Steady-State Simulator to make sure economic signs match your plant's actual profit direction."),
                        },
                        ParamDoc {
                            name: "Ideal Target & Target Wt (IRV)",
                            summary: "Preferred resting position and quadratic pull weight (active only in Target mode). Useful when you have extra degrees of freedom and want an MV (like a valve or bypass) parked near a sweet spot rather than sitting on a limit.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "SS Max Move",
                            summary: "Limits how far an MV's Stage-1 steady-state target may move away from its current Measurement (0 = unlimited inside [Op Low, Op High]).",
                            tip: None,
                        },
                    ],
                },
                HelpSection {
                    heading: "LP Cost Calculator (Direct + Priced CV Projection)",
                    params: &[
                        ParamDoc {
                            name: "LP Cost Calculator...",
                            summary: "Opens the economic projection modal to compute MV LP Costs from Direct MV Costs plus Priced CV streams (utilities/products) using live Master Model gains: Total MV LP Cost = Direct MV Cost + Σ (Gain × Scale × CV Cost).",
                            tip: Some("All steady-state economics live strictly on MVs so there is one clean source of truth and zero double-counting."),
                        },
                    ],
                },
                HelpSection {
                    heading: "CV Integrating & Ramp Balance",
                    params: &[
                        ParamDoc {
                            name: "Integrating & Ramp Max Imb",
                            summary: "Flags integrating (ramp) CVs so Stage 1 solves for zero net tail ramp slope (mass/energy balance) instead of a fixed steady-state level, capped by Ramp Max Imb when correcting out-of-band levels.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::OptLpCostCalc => TopicSpec {
            title: "LP Cost Calculator",
            subtitle: "Project utility and product stream economics from CVs onto MVs using live Master Model gains.",
            workspace: "OPTIMIZATION",
            sections: &[HelpSection {
                heading: "Building & Applying the Economic Table",
                params: &[
                    ParamDoc {
                        name: "Add Priced CV",
                        summary: "Select any CV that represents a utility consumption or product stream (e.g. fuel/steam valve, power kW, bottoms/overhead flow). Its steady-state gains from every MV are pulled automatically from your Master Model.",
                        tip: Some("Only add CVs that have a real monetary cost or product value — pure quality/safety limits do not need LP costs."),
                    },
                    ParamDoc {
                        name: "Cost (+) / Value (−)",
                        summary: "Monetary cost or value per engineering unit of that CV stream. Positive (+) means a cost to minimize (e.g. steam, fuel gas, power); Negative (−) means a valuable product to maximize.",
                        tip: Some("Use consistent currency/time units across all streams (e.g. $/bph or $/ton). Only relative ratios matter for the LP optimum."),
                    },
                    ParamDoc {
                        name: "Gain Scale (default 1.0)",
                        summary: "Optional unit-conversion factor multiplied by the Master Model gain before pricing. Use 1.0 when the CV is already measured in the same flow/energy units as its price; use a conversion factor (e.g. 0.5) when a CV is a valve %OP representing flow.",
                        tip: Some("Check the CV's engineering units shown under its column name — '%' usually signals a conversion factor is needed, while flow units like 'bph' or 't/h' normally stay at 1.0."),
                    },
                    ParamDoc {
                        name: "Direct Cost (MV Column)",
                        summary: "Monetary cost (+) or product value (−) directly per unit of an MV (e.g. a priced feed flow or direct product draw SP). Leave at 0 for MVs like temperature or pressure whose economic impact comes purely through the CVs.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Total LP Cost",
                        summary: "Computed automatically as Direct MV Cost + Σ (Model Gain × Gain Scale × CV Cost/Value). Clicking 'Apply to MVs & Close' writes these totals into each MV's LP Cost and switches non-zero MVs to Min Cost mode.",
                        tip: None,
                    },
                ],
            }],
        },

        HelpTopic::OptPriorityLadder => TopicSpec {
            title: "Constraint Priority Ladder",
            subtitle: "Exact lexicographic shedding order resolved sequentially by Stage-1 LP/QP.",
            workspace: "OPTIMIZATION",
            sections: &[HelpSection {
                heading: "Lexicographic Ranking",
                params: &[
                    ParamDoc {
                        name: "Rank (1 = Protected First · 'off' = Disabled)",
                        summary: "Stage 1 solves feasibility strictly tier-by-tier from the lowest Rank number to the highest. Higher-priority limits are locked at their minimum achievable violation before lower-priority ranks or economics are even considered.",
                        tip: Some("Give safety and equipment constraints distinct top ranks (e.g. 5, 10) and group tradeable product qualities at the same rank (e.g. 30) so ECE balances them."),
                    },
                    ParamDoc {
                        name: "Constraint (Upper Limit vs. Lower Limit)",
                        summary: "Each CV's Upper and Lower limit appears as its own independent row so you can protect a critical High limit (e.g. max product quality or max ΔP) at a stricter rank than its Low limit — or turn one side off completely.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "SS Concern (SS ECE)",
                        summary: "Within the SAME rank tier, if two constraints cannot both be satisfied simultaneously, Stage 1 shares the unavoidable violation proportionally to each limit's SS Concern (ECE). Clearing ECE or Rank moves the limit into Monitoring Only.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Limit (Operator Limit)",
                        summary: "Active steady-state bound (Op High for Upper Limit, Op Low for Lower Limit) edited directly here and synchronized across Configuration, Optimization, and Simulation.",
                        tip: None,
                    },
                ],
            }],
        },

        HelpTopic::OptSteadyStateSim => TopicSpec {
            title: "Steady-State Simulator (Stage-1 Sandbox)",
            subtitle: "Test starting plant measurements, feedforward DV steps, active constraints, and shadow prices.",
            workspace: "OPTIMIZATION",
            sections: &[HelpSection {
                heading: "Inputs, Outputs & Diagnostics",
                params: &[
                    ParamDoc {
                        name: "Service (On / Off)",
                        summary: "Simulates taking an MV out of Remote Cascade (Off freezes Δu_ss = 0 so remaining MVs compensate) or turning a CV off (monitoring only, ignored by Stage 1).",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Measurement & DV Step (ΔDV)",
                        summary: "Current starting operating point (shared with the Dynamic Simulator and saved in your .amsp project). For DVs, enter a non-zero ΔDV in the SS Move column to simulate an immediate steady-state feedforward disturbance.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "SS Value & SS Move",
                        summary: "Stage-1 optimal steady-state target and required total change from current Measurement. These exact targets feed into Stage 2 as the long-horizon steady-state goal.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Shadow Price (Marginal Value)",
                        summary: "Exact dual multiplier (marginal LP objective improvement per 1 EU relaxation of a binding limit). A large Shadow Price highlights the true economic bottleneck of the unit — relaxing that limit by 1 unit yields that much economic gain.",
                        tip: Some("Only binding limits have a non-zero Shadow Price; if an unexpected limit has a huge Shadow Price, double-check its Rank and LP Costs."),
                    },
                    ParamDoc {
                        name: "Status & KPI Banner",
                        summary: "FEASIBLE means all active CV limits are met simultaneously; CONSTRAINT SHEDDING means a rank conflict forced a lower-priority violation (check High/Low Violation pills). LP OBJ shows the total economic cost and BINDING counts active constraints.",
                        tip: None,
                    },
                ],
            }],
        },

        HelpTopic::SimControlsAndTrends => TopicSpec {
            title: "Dynamic Simulator Controls & Horizon Trends",
            subtitle: "Closed-loop Clarabel DMC workbench running the exact apc_engine controller.",
            workspace: "SIMULATION",
            sections: &[
                HelpSection {
                    heading: "Simulation Controls",
                    params: &[
                        ParamDoc {
                            name: "Solve / Reset (t=0) / Step 1 / Step +N / Play",
                            summary: "Solve previews the current horizon non-destructively without advancing time (ideal for inspecting your t = 0 move plan). Step 1, Step +N, and Play execute closed-loop scans against the simulated plant and record history; Reset (t=0) returns to your starting measurements.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "M (Control Horizon)",
                            summary: "Live Stage-2 control horizon M — the number of future MV move decisions solved per scan. Works together with the Block toggle to determine both move spacing and how far across P the move plan reaches.",
                            tip: Some("Try M = 20–30 with Block ON for a fast, smooth horizon that settles cleanly all the way to steady state."),
                        },
                        ParamDoc {
                            name: "Block (Move Blocking)",
                            summary: "Toggles increasing-spacing move blocking on or off. With Block ON (default), the M moves are spaced smoothly across ~75% of P (first 3 scans exact 1-scan steps, then progressively wider blocks — shown next to P, e.g. '30 blk→137m'). With Block OFF, all M moves are packed as dense 1-scan steps right after t = 0.",
                            tip: Some("Compare Block ON vs. OFF here — Block ON prevents mid-horizon MV dips on slow CVs without needing dense M = 100."),
                        },
                        ParamDoc {
                            name: "Robustness Slider (0.0 – 10.0)",
                            summary: "Live master detuning dial. Dragging it right scales MV move suppression R exponentially (badge shows R× multiplier) and damps observer feedback while keeping Stage-1 SS Targets untouched.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Plant Mismatch (Gain ×, Extra Deadtime, Noise σ)",
                            summary: "Optional simulated plant-model error applied during Step 1 / Step +N / Play. Lets you stress-test whether your R-Wt, Bias Flt, Observer, and Robustness settings stay stable under real-world modeling error.",
                            tip: Some("Test Gain × = 1.5 and Extra Deadtime = 2 scans on sensitive loops before commissioning."),
                        },
                        ParamDoc {
                            name: "Auto-Solve & Pop Out Trends",
                            summary: "Auto-Solve re-runs preview automatically on every edit (kept OFF by default so editing multiple numbers stays instant). Pop Out Trends opens the Trend Wall in a dedicated native OS window for a second monitor.",
                            tip: None,
                        },
                    ],
                },
                HelpSection {
                    heading: "Reading the Horizon Trend Plots",
                    params: &[
                        ParamDoc {
                            name: "Open-Loop Pred (Blue Dashed) vs. Closed-Loop Pred (Green Solid)",
                            summary: "Open-Loop Pred shows where each CV will drift if all MVs freeze right now (due to past moves, DV steps, and observer bias). Closed-Loop Pred shows the predicted CV trajectory when the controller executes its planned MV moves.",
                            tip: Some("Once the controller settles and all MV moves finish, Open-Loop and Closed-Loop curves merge into one flat line."),
                        },
                        ParamDoc {
                            name: "Stage-1 SS Target (Pink Dotted) & Control Horizon M Marker (Yellow Vertical)",
                            summary: "Pink dotted line shows Stage 1's optimal steady-state target. The yellow vertical line marks the end of the planned MV move horizon: when Block is ON it reaches across the full blocked span (~75% of P), and when Block is OFF it sits at M scans.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Past Measured (White Solid), NOW (Gray Vertical) & Limits (Red Dashed)",
                            summary: "White solid lines show recorded closed-loop history as you step forward in time; the gray vertical line marks the current scan (NOW); red dashed lines show active Op Low and Op High limits.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::SimInputs => TopicSpec {
            title: "Simulator Inputs Table (MVs & DVs)",
            subtitle: "Live MV tuning, directional anti-windup testing, and feedforward DV disturbance injection.",
            workspace: "SIMULATION",
            sections: &[HelpSection {
                heading: "Input Columns",
                params: &[
                    ParamDoc {
                        name: "Plot & Service (On / Off)",
                        summary: "Plot pins or unpins this variable on the Horizon Trend Wall. Service toggles whether an MV is available in RCAS (Off freezes the MV at Δu = 0 so active MVs compensate); DVs always act as feedforward (FF).",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Windup (Free / Hi Clamp / Lo Clamp / Frozen)",
                        summary: "Tests directional valve-saturation anti-windup directly in Stage 1 and Stage 2. Hi Clamp blocks upward moves (Δu ≤ 0) while allowing downward recovery; Lo Clamp blocks downward moves (Δu ≥ 0) while allowing upward recovery; Frozen blocks both directions.",
                        tip: Some("Simulate a 100% open control valve by switching an MV to Hi Clamp and watch the remaining MVs take over cleanly."),
                    },
                    ParamDoc {
                        name: "Measurement (at t=0 vs. t>0)",
                        summary: "At t = 0, sets the starting plant operating point (shared with Optimization). For DVs at t > 0, typing a new value injects a live measured feedforward disturbance step on the next scan.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Op Low / Op High, R-Wt, MaxUp & MaxDn",
                        summary: "Live-editable MV limits, move suppression R, and asymmetric upward/downward per-scan speed limits. Changes write straight back to the active controller and take effect on the next Solve or Step.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Curr Move, SS Value & Status",
                        summary: "Curr Move is the immediate first-scan move Δu[0] that would be sent to the DCS; SS Value is Stage 1's optimal steady-state MV target; Status flags Windup clamps, MaxUp/MaxDn clamps, or Op High/Low limits.",
                        tip: None,
                    },
                ],
            }],
        },

        HelpTopic::SimOutputs => TopicSpec {
            title: "Simulator Outputs Table (CVs)",
            subtitle: "Live dynamic concern tuning, prediction error inspection, and disturbance bumping.",
            workspace: "SIMULATION",
            sections: &[HelpSection {
                heading: "Output Columns",
                params: &[
                    ParamDoc {
                        name: "Plot & Service (On / Off)",
                        summary: "Plot pins or unpins this CV on the Trend Wall. Turning Service Off temporarily turns the CV into a monitoring-only Indication (ignored by both Stage 1 and Stage 2).",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Measurement (at t=0 vs. t>0)",
                        summary: "At t = 0, sets the starting CV measurement. At t > 0, typing a new Measurement injects an immediate unmeasured step disturbance into the simulated plant so you can test feedback & Kalman observer recovery.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Op Low / Op High & Dyn ECE Lo / Hi",
                        summary: "Live-editable operator limits (Low == High for a setpoint) and Dynamic Equal Concern Errors for Lower / Upper sides. Lowering Dyn ECE tightens dynamic control on that side; 'off' disables dynamic enforcement.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Prediction, Pred Err & SS Value",
                        summary: "Prediction is the model's expected PV right now; Pred Err (bias) is Measured − Predicted (0.000 on an exact-match plant); SS Value is Stage 1's steady-state CV target.",
                        tip: None,
                    },
                    ParamDoc {
                        name: "Status Badge",
                        summary: "Summarizes the CV's current state: High/Low Violation (outside limits), High/Low Limit (binding at steady state), Ramp (integrating level), Indication (Rank/ECE off), or Normal.",
                        tip: None,
                    },
                ],
            }],
        },

        HelpTopic::CalcsOverview => TopicSpec {
            title: "Online Calculations & User Entries",
            subtitle: "Declarative Pre-Solve and Post-Solve rules evaluated deterministically every scan in Model Studio Simulator and apc_engine.",
            workspace: "CALCULATIONS",
            sections: &[
                HelpSection {
                    heading: "Execution Pipeline",
                    params: &[
                        ParamDoc {
                            name: "User Entries (UE:<Name>)",
                            summary: "Writable numeric inputs exposed over OPC UA (<Ctrl>:UE:<Name> when Operator-editable, or <Ctrl>:UE_ENG:<Name> when Engineer-only). Always clamped to [Min, Max] before formulas run. Edit them live in HMI Tuning or the Dynamic Simulator.",
                            tip: Some("Use User Entries for stream prices, steam/fuel costs, operating mode switches (0/1), target ratios, or seasonal offsets."),
                        },
                        ParamDoc {
                            name: "Pre-Solve Phase (Runs Before Interlocks & DMC)",
                            summary: "Evaluated in ascending Seq order right after OPC UA reads. Can write to Calc Variables (chaining into later rules), derived CV PVs, dynamic CV/MV operator limits (always clamped safely inside engineering [LL, HH]), CV Ranks, MV LP Costs, Targets, Weights, MaxUp/MaxDn, or MV Enabled service flags.",
                            tip: Some("Changing MV LP Costs via Pre-Solve is naturally bumpless — Stage 1 shifts the economic vertex and Stage 2 walks smoothly within MaxUp/MaxDn and Weight."),
                        },
                        ParamDoc {
                            name: "Post-Solve Phase (Runs After DMC)",
                            summary: "Evaluated in ascending Seq order after Stage 1 & Stage 2 finish. Has read access to steady-state predictions (<CV/MV>:SteadyState), CV bias, planned moves (<MV>:LastMove, <MV>:SP_Target), and SYS:ObjectiveFunction / SYS:ActiveConstraints. Writes KPI outputs to <Ctrl>:Calc:<Tag>.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Error Containment & Live HMI Hot-Edit",
                            summary: "If a formula hits a divide-by-zero, missing tag, or NaN, that rule is safely skipped (previous safe limit/value stays intact) and the error is reported in <Ctrl>:CalcStatus. Engineers can also edit rules live in the HMI Calcs tab without restarting the controller.",
                            tip: None,
                        },
                    ],
                },
            ],
        },

        HelpTopic::CalcsExamples => TopicSpec {
            title: "Formula Syntax & Real-Plant Examples",
            subtitle: "Supported operators, built-in functions, variable syntax, and copy-pasteable APC calculation patterns.",
            workspace: "CALCULATIONS",
            sections: &[
                HelpSection {
                    heading: "Operators, Functions & Tag Syntax",
                    params: &[
                        ParamDoc {
                            name: "Operators & Logic",
                            summary: "Arithmetic: +  -  *  /  %  ^ (power). Comparisons: <  <=  >  >=  ==  != (return 1.0 or 0.0). Boolean logic: &&  ||  !. Parentheses () control grouping.",
                            tip: None,
                        },
                        ParamDoc {
                            name: "Built-In Functions",
                            summary: "if(cond, then_val, else_val), clamp(x, lo, hi), min(a, b, ...), max(a, b, ...), abs(x), sqrt(x), exp(x), ln(x), log10(x), pow(a, b), round(x), floor(x), ceil(x), sign(x), isnan(x), prev(default) (this rule's value from the previous scan).",
                            tip: Some("prev(default) is great for first-order smoothing filters, e.g. 0.2 * raw + 0.8 * prev(raw)."),
                        },
                        ParamDoc {
                            name: "Readable Variables",
                            summary: "CVs: <CV>:PV, :LowLimit, :HighLimit, :RankHigh, :RankLow (Post-Solve adds :SteadyState, :Bias). MVs: <MV>:SP, :PV, :OP, :Mode, :LowLimit, :HighLimit, :LpCost, :Target, :Weight, :MaxUp, :MaxDn, :Enabled (Post-Solve adds :SteadyState, :LastMove, :SP_Target). DVs: <DV>:PV. User Entries: UE:<Name>. Prior Calcs: Calc:<Tag>. Permissives: Perm:<Name>. System (Post-Solve): SYS:ObjectiveFunction, SYS:ActiveConstraints, SYS:Feasible.",
                            tip: None,
                        },
                    ],
                },
                HelpSection {
                    heading: "Real-Plant Examples",
                    params: &[
                        ParamDoc {
                            name: "1. Live Utility / Product Pricing -> MV LP Costs",
                            summary: "Create User Entries Steam_Price (25) and Feed_Margin (80). Add Pre-Solve rules:\n• Target MV:LpCost (FC_FEED_SP)   =  -UE:Feed_Margin\n• Target MV:LpCost (FC_REBOIL_SP) =  UE:Steam_Price\n• Target MV:LpCost (PC_TOP_SP)    =  UE:Steam_Price * 0.4",
                            tip: Some("Negative LP Cost maximizes an MV; positive minimizes it. Updating one price updates every linked MV on the next scan."),
                        },
                        ParamDoc {
                            name: "2. Summer / Winter (or Max Feed / Min Steam) Switch",
                            summary: "Create User Entry Op_Mode (0 = Summer/Max Feed, 1 = Winter/Min Steam, Min 0, Max 1). Add Pre-Solve rules:\n• Target MV:LpCost (FC_FEED_SP)   =  if(UE:Op_Mode == 1, -10, -50)\n• Target MV:LpCost (FC_REBOIL_SP) =  if(UE:Op_Mode == 1, 40, 10)\n• Target CV:HighLimit (RVP_CV)    =  if(UE:Op_Mode == 1, 90, 60)",
                            tip: Some("Chain nested if() calls for 3+ modes: if(UE:Op_Mode == 0, -50, if(UE:Op_Mode == 1, -20, 0))."),
                        },
                        ParamDoc {
                            name: "3. Dynamic Coupled Ratio Limit (Reflux-to-Feed)",
                            summary: "Keep minimum reflux flow proportional to feed rate using a User Entry Min_RR:\n• Target MV:LowLimit (FC_REFLUX_SP) = clamp(FI_FEED_PV:PV * UE:Min_RR, 80, 160)",
                            tip: Some("Always wrap dynamic limits with clamp() — apc_engine also enforces engineering [LL, HH] bounds automatically."),
                        },
                        ParamDoc {
                            name: "4. Derived / Pressure-Compensated CV Measurement",
                            summary: "Compute a pressure-compensated tray temperature before DMC solves:\n• Target CV:PV (PCT_TOP_CV) = TI_TOP_PV:PV - 1.85 * (PC_TOP_SP:SP - 14.0)",
                            tip: None,
                        },
                        ParamDoc {
                            name: "5. Filtered Post-Solve KPI (Specific Steam Ratio)",
                            summary: "Publish a smoothed steam-per-ton KPI to OPC UA (<Ctrl>:Calc:Steam_Ratio):\n• Phase Post-Solve, Target Calc Variable (Steam_Ratio) =\n  0.2 * (FC_REBOIL_SP:SteadyState / max(FC_FEED_SP:SteadyState, 1.0)) + 0.8 * prev(1.5)",
                            tip: None,
                        },
                    ],
                },
            ],
        },
    }
}
