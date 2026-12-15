// tests/phase3_features_tests.rs
// Verifies AuTHRity 2.0 Phase 1-3 engine features:
//   1. Split CV High/Low Priority Ranks in Stage 1 LP/QP & Stage 2 Dynamic QP
//   2. MV Steady-State Travel Limit (`max_ss_move`) & Move Deadband (`min_move`)
//   3. Integrating / Ramp CV Stage 1 Zero-Slope Balance
//   4. Intermittent / Lab Analyzer Bias Hold between fresh updates
//   5. Variable Nonlinear Transforms (PWL & Log) inside DmcController

mod test_helpers;

use authrity_apc_engine::config::{MvWindupStatus, OptimizationMode, VariableTransform};
use authrity_apc_engine::dmc::DmcController;
use clarabel::solver::SolverStatus;

#[test]
fn test_split_high_low_ranks_and_mv_ss_limit_and_deadband() {
    // 2 CVs driven positively by 1 MV (creating a deliberate conflict between CV1 High and CV2 Low!)
    let mut model = test_helpers::create_simple_1x1_model();
    let mut cv2 = model.variables.cvs[0].clone();
    cv2.name = "CV2".to_string();
    cv2.optimization_mode = OptimizationMode::Zone;
    // CV1 High limit is Rank 1 (safety!), CV1 Low limit is Rank 4
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].rank = 1;
    model.variables.cvs[0].rank_low = Some(4);
    // CV2 High limit is Rank 4, CV2 Low limit is Rank 2 (lower priority than CV1 High!)
    cv2.rank = 4;
    cv2.rank_low = Some(2);
    model.variables.cvs.push(cv2);

    // Both CVs have positive gain +1.0 to MV1
    model.physics.step_coefficients = vec![
        vec![vec![1.0; 10]],
        vec![vec![1.0; 10]],
    ];

    let mut ctrl = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    // Conflict: CV1 is at 50 with High=48 (wants MV down by -2), CV2 is at 50 with Low=55 (wants MV up by +5).
    // Because CV1 High (Rank 1) outranks CV2 Low (Rank 2), Stage 1 MUST satisfy CV1 High (MV <= 48)!
    let res = ctrl.next_move(
        &[50.0, 50.0],
        &[45.0, 55.0],
        &[50.0],
        &[],
        &[50.0],
        &[10.0],
        &[90.0],
        &[20.0, 55.0], // cv_min: CV2 Low=55 violated
        &[48.0, 90.0], // cv_max: CV1 High=48 violated
        &[1.0, 1.0],        &[0.1],
        false,
    );
    assert!(matches!(res.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        res.cv_ss_targets[0] <= 48.05,
        "Rank 1 High limit on CV1 must win over Rank 2 Low limit on CV2, got CV1_ss={:.3}",
        res.cv_ss_targets[0]
    );
    assert!(res.next_move[0] < -0.5, "MV must move down to protect Rank 1 CV1 High limit");

    // Verify MV `max_ss_move` clamps Stage 1 steady-state target travel & `min_move` suppresses tiny dither moves!
    let mut m2 = test_helpers::create_simple_1x1_model();
    m2.variables.mvs[0].max_ss_move = 4.0;
    m2.variables.mvs[0].min_move = 0.25;
    m2.physics.step_coefficients = vec![vec![vec![1.0; 10]]];
    let mut c2 = DmcController::new_from_coefficients(m2.physics.step_coefficients.clone(), vec![], &m2);

    // Large error (+20) -> Stage 1 MV target must stay within current_mv + 4.0 = 54.0
    let r_big = c2.next_move(
        &[50.0], &[70.0], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[10.0], &[90.0], &[1.0], &[0.1], false,
    );
    assert!(
        r_big.mv_ss_targets[0] <= 54.05,
        "max_ss_move=4.0 must clamp Stage 1 target <= 54.0, got {:.3}",
        r_big.mv_ss_targets[0]
    );

    // Tiny error (+0.05) -> desired move < min_move (0.25) -> deadband snaps next_move to exactly 0.0!
    let r_tiny = c2.next_move(
        &[50.0], &[50.05], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[10.0], &[90.0], &[1.0], &[0.1], false,
    );
    assert_eq!(r_tiny.next_move[0], 0.0, "Move smaller than min_move deadband must snap to 0.0");
}

#[test]
fn test_integrating_cv_stage1_zero_slope_and_nonlinear_pwl_and_intermittent() {
    // 1. Integrating / Ramp CV with constant ramp curve S[k] = 0.5 * (k + 1)
    let mut ramp_model = test_helpers::create_simple_1x1_model();
    ramp_model.variables.cvs[0].is_integrating = true;
    ramp_model.variables.cvs[0].optimization_mode = OptimizationMode::Target { value: 50.0 };
    ramp_model.physics.step_coefficients = vec![vec![(1..=10).map(|k| 0.5 * k as f64).collect()]];

    let mut r_ctrl = DmcController::new_from_coefficients(
        ramp_model.physics.step_coefficients.clone(),
        vec![],
        &ramp_model,
    );
    // Start at 50, then level rises unexpectedly to 52 (unmeasured inflow ramp!) -> controller must pull MV down
    let _ = r_ctrl.next_move(
        &[50.0], &[50.0], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[20.0], &[80.0], &[1.0], &[0.2], true,
    );
    let r2 = r_ctrl.next_move(
        &[52.0], &[50.0], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[20.0], &[80.0], &[1.0], &[0.2], true,
    );
    assert!(matches!(r2.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(r2.next_move[0] < -0.5, "Integrating level rising above target must drive MV down, got {:.3}", r2.next_move[0]);

    // 2. Intermittent analyzer: stale identical PV holds open-loop bias without re-updating every scan
    let mut lab_model = test_helpers::create_simple_1x1_model();
    lab_model.variables.cvs[0].is_intermittent = true;
    lab_model.variables.cvs[0].bias_filter = 0.5;
    let mut lab_ctrl = DmcController::new_from_coefficients(
        lab_model.physics.step_coefficients.clone(),
        vec![],
        &lab_model,
    );
    let _ = lab_ctrl.next_move(
        &[50.0], &[55.0], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[20.0], &[80.0], &[1.0], &[0.5], true,
    );
    // Next scan with IDENTICAL stale PV=50.0 (analyzer hasn't updated yet)
    let stale = lab_ctrl.next_move(
        &[50.0], &[55.0], &[52.0], &[], &[50.0], &[10.0], &[90.0],
        &[20.0], &[80.0], &[1.0], &[0.5], true,
    );
    assert!(matches!(stale.status, SolverStatus::Solved | SolverStatus::AlmostSolved));

    // 3. Nonlinear PWL Transform inside DmcController: predicted_pvs & cv_ss_targets returned in RAW EU!
    let mut xf_model = test_helpers::create_simple_1x1_model();
    xf_model.variables.cvs[0].transform = VariableTransform::preset_equal_pct_valve(10.0, 90.0);
    let mut xf_ctrl = DmcController::new_from_coefficients(
        xf_model.physics.step_coefficients.clone(),
        vec![],
        &xf_model,
    );
    let r_xf = xf_ctrl.next_move(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[10.0], &[90.0],
        &[20.0], &[80.0], &[1.0], &[0.1], true,
    );
    assert!(matches!(r_xf.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(r_xf.next_move[0] > 0.1, "PWL-transformed CV below target must move MV up");
    assert!(
        (r_xf.cv_ss_targets[0] - 60.0).abs() < 0.2,
        "cv_ss_targets must be inverted back to raw EU (~60.0), got {:.3}",
        r_xf.cv_ss_targets[0]
    );
}

#[test]
fn test_disabled_rank_9999_and_ece_1e6_ignored_and_rank_tiers_preserved() {
    use authrity_apc_engine::steady_state::{solve_steady_state, SteadyStateInput, ECE_DISABLED, RANK_DISABLED};
    use nalgebra::DMatrix;

    // 2 CVs, 1 MV (gain = +1.0 for both CVs).
    // CV0: Indication-only (Rank = 9999, high = 55.0) — MUST NOT block MV economics!
    // CV1: Active High Limit (Rank = 30, ECE = 0.5, high = 75.0), Disabled Low Limit (Rank = 9999, ECE = 1e6).
    // MV: LP cost = -10.0 (maximize MV), bounds [0, 100], starting at u = 50, y_free = [50, 50].
    let g = DMatrix::from_row_slice(2, 1, &[1.0, 1.0]);
    let res = solve_steady_state(&SteadyStateInput {
        gain_matrix: &g,
        y_ss_free: &[50.0, 50.0],
        u_curr: &[50.0],
        mv_low: &[0.0],
        mv_high: &[100.0],
        mv_available: &[true],
        mv_windup: &[],
        mv_max_ss_move: &[0.0],
        mv_lp_costs: &[-10.0],
        mv_quad_costs: &[1e-4],
        mv_target_weights: &[0.0],
        mv_targets: &[50.0],
        cv_low: &[0.0, 60.0],
        cv_high: &[55.0, 75.0],
        cv_ranks_high: &[RANK_DISABLED, 30],
        cv_ranks_low: &[RANK_DISABLED, RANK_DISABLED],
        cv_ece_high: &[ECE_DISABLED, 0.5],
        cv_ece_low: &[ECE_DISABLED, ECE_DISABLED],
        cv_lp_costs: &[0.0, 0.0],
        solver_tolerance: 1e-6,
        max_iterations: 100,
    });

    assert!(res.solved, "Stage 1 must solve cleanly");
    assert!(
        res.feasible,
        "Indication CV0 exceeding nominal 55.0 must NOT mark controller infeasible"
    );
    assert!(
        (res.mv_targets[0] - 75.0).abs() < 0.05,
        "MV must push past CV0's disabled high=55.0 up to active CV1 high=75.0, got {:.3}",
        res.mv_targets[0]
    );
    assert!(res.slack_high[0].abs() < 1e-6, "Disabled CV0 slack must be 0.0");
    assert!(res.cv_shadow_high[0].abs() < 1e-6, "Disabled CV0 shadow price must be 0.0");
    assert!(
        res.cv_shadow_high[1] > 1.0,
        "Binding active CV1 high limit must carry positive shadow price, got {:.3}",
        res.cv_shadow_high[1]
    );

    // Stage 2 test: non-contiguous ranks (5 vs 50) + disabled Indication CV (9999 / 1e6).
    // Even though CV0 is at PV = 200 (far above its nominal high = 55), because it is Rank 9999 / ECE 1e6,
    // the controller must NOT pull MV down for CV0.
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].rank = RANK_DISABLED;
    model.variables.cvs[0].rank_low = Some(RANK_DISABLED);
    model.variables.cvs[0].ece_high = Some(ECE_DISABLED);
    model.variables.cvs[0].ece_low = Some(ECE_DISABLED);
    model.variables.cvs[0].dyn_ece_high = Some(ECE_DISABLED);
    model.variables.cvs[0].dyn_ece_low = Some(ECE_DISABLED);
    model.variables.mvs[0].lp_cost = -5.0; // maximize MV

    let mut ctrl = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );
    let r = ctrl.next_move(
        &[200.0], // current_pvs: far above nominal high=55, but disabled!
        &[50.0],  // cv targets
        &[50.0],  // current_mvs
        &[],      // current_dvs
        &[50.0],  // mv_targets
        &[0.0],   // mv_min
        &[100.0], // mv_max
        &[0.0],   // cv_min
        &[55.0],  // cv_max
        &[1.0],        &[0.1],   // mv_weights
        true,
    );
    assert!(matches!(r.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r.next_move[0] > 0.1,
        "Indication CV (Rank 9999 / ECE 1e6) must NOT block MV from moving up for economics; got du={:.4}, ss_mv={:?}, ss_cv={:?}, status={:?}",
        r.next_move[0], r.mv_ss_targets, r.cv_ss_targets, r.status
    );
}

#[test]
fn test_robustness_damps_moves_and_preserves_steady_state() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].weight_r = 2.0;
    model.variables.mvs[0].max_move = 20.0;
    model.variables.cvs[0].optimization_mode = OptimizationMode::Target { value: 60.0 };

    let mut ctrl_nom = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );
    let r_nom = ctrl_nom.next_move(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[20.0], &[80.0], &[1.0], &[2.0], false,
    );

    let mut ctrl_rob = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );
    ctrl_rob.set_robustness(5.0); // R scaled by 10x, bias filter damped
    let r_rob = ctrl_rob.next_move(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[20.0], &[80.0], &[1.0], &[2.0], false,
    );

    assert!(matches!(r_nom.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(matches!(r_rob.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_rob.next_move[0].abs() < r_nom.next_move[0].abs() * 0.7,
        "Higher robustness must calm dynamic MV move: nom={:.4}, rob={:.4}",
        r_nom.next_move[0],
        r_rob.next_move[0]
    );
    assert!(
        (r_rob.mv_ss_targets[0] - r_nom.mv_ss_targets[0]).abs() < 1e-4,
        "Robustness must NOT alter Stage-1 steady-state target: nom={:.4}, rob={:.4}",
        r_nom.mv_ss_targets[0],
        r_rob.mv_ss_targets[0]
    );
}

#[test]
fn test_move_blocking_long_horizon_and_six_tier_rank_strictness() {
    // 1. Verify logarithmic move blocking schedule & valid expanded plan on a P=180, M=30 model
    let (times, spans) = DmcController::build_move_block_schedule(180, 30, true);
    assert_eq!(times.len(), 12, "P=180, M=30 should compress cleanly to 12 logarithmic blocks");
    assert_eq!(&times[0..3], &[0, 1, 2], "First 3 scans must remain exact 1-scan moves");
    assert_eq!(spans[0], 1, "Immediate move at t=0 must have span 1 (exact MaxMove)");
    assert!(*times.last().unwrap() >= 90, "Blocked horizon should span deep into slow 180m dynamics");

    // Build a P=180 1x1 FOPDT model and verify Move Blocking tracks cleanly & respects MaxMove at t=0
    let mut m = test_helpers::create_simple_1x1_model();
    m.tuning.prediction_horizon = 180;
    m.tuning.control_horizon = 30;
    m.tuning.move_blocking = true;
    m.variables.mvs[0].max_move = 1.0;
    m.variables.mvs[0].weight_r = 0.5;
    m.variables.cvs[0].optimization_mode = OptimizationMode::Target { value: 60.0 };
    let curve: Vec<f64> = (1..=180)
        .map(|k| 1.0 * (1.0 - (-(k as f64) / 25.0).exp()))
        .collect();
    m.physics.step_coefficients = vec![vec![curve]];

    let mut ctrl = DmcController::new_from_coefficients(
        m.physics.step_coefficients.clone(),
        vec![],
        &m,
    );
    let r = ctrl.next_move(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[20.0], &[80.0], &[1.0], &[0.5], false,
    );
    assert!(matches!(r.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(r.next_move[0] > 0.2 && r.next_move[0] <= 1.0 + 1e-6, "First move must respect MaxMove=1.0, got {:.4}", r.next_move[0]);
    assert!(r.future_plan.len() > 30, "Expanded future_plan must span beyond M=30 with move blocking, len={}", r.future_plan.len());
    let total_plan: f64 = r.future_plan.iter().sum();
    assert!((total_plan - 10.0).abs() < 1.5, "Cumulative blocked MV plan should drive CV +10 (gain=1.0), got {:.3}", total_plan);

    // 2. Verify 6 distinct rank tiers [5, 10, 20, 30, 40, 50] NEVER collapse Rank 5 & Rank 10 in Stage 2!
    let mut m6 = test_helpers::create_simple_1x1_model();
    m6.variables.mvs[0].max_move = 20.0;
    m6.variables.mvs[0].weight_r = 0.01;
    // Create 6 CVs with ranks [5, 10, 20, 30, 40, 50], where Rank 5 (CV0) wants MV DOWN (violating High)
    // and Rank 10 (CV1) wants MV UP (violating Low) — direct conflict!
    let base_cv = m6.variables.cvs[0].clone();
    m6.variables.cvs.clear();
    for (idx, rk) in [5u32, 10, 20, 30, 40, 50].iter().enumerate() {
        let mut c = base_cv.clone();
        c.name = format!("CV_{}", rk);
        c.rank = *rk;
        c.rank_low = Some(*rk);
        c.ece_high = Some(1.0);
        c.ece_low = Some(1.0);
        c.dyn_ece_high = Some(1.0);
        c.dyn_ece_low = Some(1.0);
        c.optimization_mode = OptimizationMode::Zone;
        if idx == 0 {
            c.limits.low = 0.0;
            c.limits.high = 50.0; // CV0 starts at 60 -> violates High, needs MV DOWN
        } else if idx == 1 {
            c.limits.low = 60.0; // CV1 starts at 50 -> violates Low, needs MV UP
            c.limits.high = 100.0;
        } else {
            c.limits.low = 0.0;
            c.limits.high = 100.0;
        }
        m6.variables.cvs.push(c);
    }
    let step = vec![0.0, 0.2, 0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
    m6.physics.step_coefficients = vec![vec![step]; 6];

    let mut c6 = DmcController::new_from_coefficients(
        m6.physics.step_coefficients.clone(),
        vec![],
        &m6,
    );
    let r6 = c6.next_move(
        &[60.0, 50.0, 50.0, 50.0, 50.0, 50.0],
        &[50.0; 6],
        &[50.0],
        &[],
        &[50.0],
        &[0.0],
        &[100.0],
        &[0.0, 60.0, 0.0, 0.0, 0.0, 0.0],
        &[50.0, 100.0, 100.0, 100.0, 100.0, 100.0],
        &[1.0; 6],
        &[0.01],
        false,
    );
    assert!(matches!(r6.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r6.next_move[0] < -2.0,
        "In 6-tier hierarchy [5,10,20,30,40,50], Rank 5 High violation MUST strictly beat Rank 10 Low violation (MV must move DOWN), got {:.4}",
        r6.next_move[0]
    );
}

#[test]
fn test_directional_windup_and_asymmetric_max_move() {
    // 1. Directional Anti-Windup:
    //    - High clamp blocks upward moves (Δu <= 0, mv_ss <= u_curr) when CV wants MV UP,
    //      yet STILL allows downward moves when CV wants MV DOWN!
    //    - Low clamp blocks downward moves (Δu >= 0, mv_ss >= u_curr) when CV wants MV DOWN,
    //      yet STILL allows upward moves when CV wants MV UP!
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].max_move = 5.0;
    model.variables.mvs[0].weight_r = 0.05;
    model.variables.cvs[0].optimization_mode = OptimizationMode::Target { value: 60.0 };

    let mut ctrl = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    // CV target=60, PV=50 -> wants MV UP. With Windup::High, MV must NOT move UP!
    let r_hi_block = ctrl.preview_move_with_windup(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.05], &[true], &[MvWindupStatus::High],
    );
    assert!(matches!(r_hi_block.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_hi_block.next_move[0] <= 1e-6 && r_hi_block.mv_ss_targets[0] <= 50.0 + 1e-4,
        "Windup::High must block upward MV moves in both Stage 1 & 2: du={:.5}, ss={:.4}",
        r_hi_block.next_move[0], r_hi_block.mv_ss_targets[0]
    );

    // CV target=40, PV=50 -> wants MV DOWN. With Windup::High, MV MUST still move DOWN freely!
    let r_hi_allow_dn = ctrl.preview_move_with_windup(
        &[50.0], &[40.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.05], &[true], &[MvWindupStatus::High],
    );
    assert!(matches!(r_hi_allow_dn.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_hi_allow_dn.next_move[0] < -1.0 && r_hi_allow_dn.mv_ss_targets[0] < 45.0,
        "Windup::High must STILL allow downward MV moves: du={:.5}, ss={:.4}",
        r_hi_allow_dn.next_move[0], r_hi_allow_dn.mv_ss_targets[0]
    );

    // CV target=40, PV=50 -> wants MV DOWN. With Windup::Low, MV must NOT move DOWN!
    let r_lo_block = ctrl.preview_move_with_windup(
        &[50.0], &[40.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.05], &[true], &[MvWindupStatus::Low],
    );
    assert!(matches!(r_lo_block.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_lo_block.next_move[0] >= -1e-6 && r_lo_block.mv_ss_targets[0] >= 50.0 - 1e-4,
        "Windup::Low must block downward MV moves in both Stage 1 & 2: du={:.5}, ss={:.4}",
        r_lo_block.next_move[0], r_lo_block.mv_ss_targets[0]
    );

    // CV target=60, PV=50 -> wants MV UP. With Windup::Low, MV MUST still move UP freely!
    let r_lo_allow_up = ctrl.preview_move_with_windup(
        &[50.0], &[60.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.05], &[true], &[MvWindupStatus::Low],
    );
    assert!(matches!(r_lo_allow_up.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_lo_allow_up.next_move[0] > 1.0 && r_lo_allow_up.mv_ss_targets[0] > 55.0,
        "Windup::Low must STILL allow upward MV moves: du={:.5}, ss={:.4}",
        r_lo_allow_up.next_move[0], r_lo_allow_up.mv_ss_targets[0]
    );

    // 2. Asymmetric MaxMove Up / Down:
    //    Slow opening (+0.5 / scan), fast emergency cut (-3.0 / scan)
    let mut asym = test_helpers::create_simple_1x1_model();
    asym.variables.mvs[0].max_move = 0.5;
    asym.variables.mvs[0].max_move_down = Some(3.0);
    asym.variables.mvs[0].weight_r = 0.01;
    asym.variables.cvs[0].optimization_mode = OptimizationMode::Target { value: 65.0 };

    let mut ctrl_asym = DmcController::new_from_coefficients(
        asym.physics.step_coefficients.clone(),
        vec![],
        &asym,
    );

    // Wants large UP move -> capped strictly at +0.5
    let r_up = ctrl_asym.preview_move_with_windup(
        &[50.0], &[65.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.01], &[true], &[MvWindupStatus::Free],
    );
    assert!(matches!(r_up.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_up.next_move[0] > 0.45 && r_up.next_move[0] <= 0.5 + 1e-4,
        "Asymmetric MaxMove Up=0.5 must cap upward move at +0.5: got {:.4}",
        r_up.next_move[0]
    );

    // Wants large DOWN move -> permitted up to -3.0!
    let r_dn = ctrl_asym.preview_move_with_windup(
        &[50.0], &[35.0], &[50.0], &[], &[50.0], &[0.0], &[100.0], &[0.0], &[100.0],
        &[1.0], &[0.01], &[true], &[MvWindupStatus::Free],
    );
    assert!(matches!(r_dn.status, SolverStatus::Solved | SolverStatus::AlmostSolved));
    assert!(
        r_dn.next_move[0] < -2.5 && r_dn.next_move[0] >= -3.0 - 1e-4,
        "Asymmetric MaxMove Down=3.0 must permit fast cut up to -3.0: got {:.4}",
        r_dn.next_move[0]
    );
}
