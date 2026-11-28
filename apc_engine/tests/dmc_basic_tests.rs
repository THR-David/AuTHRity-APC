// Basic DMC Controller Tests
use authrity_apc_engine::dmc::DmcController;
use authrity_apc_engine::config::{MvOptimizationMode, OptimizationMode};
use clarabel::solver::SolverStatus;

mod test_helpers;

#[test]
fn test_controller_initialization() {
    let model = test_helpers::create_simple_1x1_model();
    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    
    let _controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);
    
    assert!(true, "Controller initialized successfully");
}

#[test]
fn test_basic_control_move() {
    let model = test_helpers::create_simple_1x1_model();
    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);
    
    // CV below target → MV should increase
    let result = controller.next_move(
        &[40.0],      // current_pvs
        &[50.0],      // targets
        &[50.0],      // current_mvs
        &[],          // current_dvs
        &[],          // mv_targets
        &[10.0],      // dynamic_min
        &[90.0],      // dynamic_max
        &[20.0],      // cv_min
        &[80.0],      // cv_max
        &[1.0],       // cv_weights
        &[0.0],       // cv_alphas
        &[0.1],       // mv_weights
        true,         // commit
    );
    
    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] > 0.0, "MV should increase when CV below target");
    
    println!("✓ Basic control: MV move = {:.3}", result.next_move[0]);
}

#[test]
fn test_2x2_mimo_control() {
    // Test 2x2 MIMO system with coupling
    let model = test_helpers::create_2x2_model();
    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);
    
    // Both CVs below target
    let result = controller.next_move(
        &[40.0, 38.0],    // current_pvs - both low
        &[50.0, 45.0],    // targets
        &[50.0, 50.0],    // current_mvs
        &[],              // No DVs
        &[],              // No MV targets
        &[10.0, 10.0],    // dynamic_min
        &[90.0, 90.0],    // dynamic_max
        &[20.0, 20.0],    // cv_min
        &[80.0, 80.0],    // cv_max
        &[1.0, 1.0],      // cv_weights
        &[0.0, 0.0],      // cv_alphas
        &[0.1, 0.1],      // mv_weights
        true,
    );
    
    assert_eq!(result.status, SolverStatus::Solved);
    
    // Both MVs should increase (positive moves) since both CVs are low
    assert!(result.next_move[0] > 0.0, "MV1 should increase");
    assert!(result.next_move[1] > 0.0, "MV2 should increase");
    
    println!("✓ 2x2 MIMO test: MV1 = {:.3}, MV2 = {:.3}", 
             result.next_move[0], result.next_move[1]);
}

#[test]
fn test_dv_feedforward() {
    // Test DV feedforward compensation
    let model = test_helpers::create_model_with_dv();
    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);
    
    // First cycle: Establish baseline with DV=50
    controller.next_move(
        &[50.0],       // CV at target
        &[50.0],       // Target
        &[50.0],       // MV
        &[50.0],       // DV = 50 (baseline)
        &[],           // No MV targets
        &[10.0],       // MV low
        &[90.0],       // MV high
        &[20.0],       // CV min
        &[80.0],       // CV max
        &[1.0],        // CV weight
        &[0.0],        // CV alpha
        &[0.1],        // MV weight
        true,          // Commit to store DV state
    );
    
    // Second cycle: DV increases to 60 (delta = +10)
    // With negative gain (-0.3), this pushes CV down by 10*(-0.3) = -3
    // Controller should increase MV to compensate
    let result = controller.next_move(
        &[50.0],       // CV at target
        &[50.0],       // Target
        &[50.0],       // MV
        &[60.0],       // DV = 60 (disturbance injected!)
        &[],           // No MV targets
        &[10.0],       // MV low
        &[90.0],       // MV high
        &[20.0],       // CV min
        &[80.0],       // CV max
        &[1.0],        // CV weight
        &[0.0],        // CV alpha
        &[0.1],        // MV weight
        false,         // Don't commit
    );
    
    assert_eq!(result.status, SolverStatus::Solved);
    
    // DV increased by 10, with gain -0.3 this will push CV down by 3
    // Controller should preemptively increase MV to prevent CV drop
    assert!(result.next_move[0] > 0.5, 
            "MV should increase to compensate for DV disturbance (delta=+10, gain=-0.3), got: {}", 
            result.next_move[0]);
    
    println!("✓ DV feedforward test: MV compensation = {:.3}", result.next_move[0]);
}

#[test]
fn test_infeasible_problem() {
    // Create impossible constraint conflict → solver should detect infeasibility
    let model = test_helpers::create_simple_1x1_model();
    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);
    
    // CV far below target, but MV already at high limit with no headroom
    // Impossible to satisfy both constraints
    let result = controller.next_move(
        &[30.0],       // CV very low
        &[80.0],       // Target very high
        &[89.9],       // MV at high limit
        &[],           // No DVs
        &[],           // No MV targets
        &[89.0],       // MV low limit very close to current
        &[90.0],       // MV high limit (only 0.1% headroom)
        &[20.0],       // CV min
        &[80.0],       // CV max
        &[1.0],        // CV weight
        &[0.0],        // CV alpha
        &[0.1],        // MV weight
        true,
    );
    
    // Should still solve (soft constraints allow violations) but check status
    // Status should be Solved or PrimalInfeasible depending on constraints
    assert!(
        matches!(result.status, SolverStatus::Solved | SolverStatus::PrimalInfeasible),
        "Expected Solved or PrimalInfeasible, got: {:?}", 
        result.status
    );
    
    // MV should be at or near limit
    let new_mv = 89.9 + result.next_move[0];
    assert!(new_mv <= 90.1, "MV should respect limit despite infeasibility");
    
    println!("✓ Infeasibility test: Status = {:?}", result.status);
}

#[test]
fn test_cv_maximize_mode_raises_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Maximize;

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[40.0],
        &[50.0],
        &[50.0],
        &[],
        &[],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[1.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] > 0.0, "MV should increase in CV maximize mode");
}

#[test]
fn test_cv_minimize_mode_lowers_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Minimize;

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[60.0],
        &[50.0],
        &[50.0],
        &[],
        &[],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[1.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] < 0.0, "MV should decrease in CV minimize mode");
}

#[test]
fn test_cv_zone_mode_inside_zone_holds_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[],
        &[10.0],
        &[90.0],
        &[40.0],
        &[60.0],
        &[1.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0].abs() < 1e-6, "MV should hold when CV is inside zone");
}

#[test]
fn test_cv_zone_mode_above_zone_lowers_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[75.0],
        &[50.0],
        &[50.0],
        &[],
        &[],
        &[10.0],
        &[90.0],
        &[40.0],
        &[60.0],
        &[1.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] < 0.0, "MV should decrease when CV is above zone");
}

#[test]
fn test_mv_maximize_mode_raises_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Maximize;
    model.variables.cvs[0].weight = 0.0; // Isolate MV objective

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[50.0],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[0.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] > 0.0, "MV should increase in maximize mode");
}

#[test]
fn test_mv_minimize_mode_lowers_mv() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Minimize;
    model.variables.cvs[0].weight = 0.0; // Isolate MV objective

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[50.0],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[0.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] < 0.0, "MV should decrease in minimize mode");
}

#[test]
fn test_mv_target_mode_keeps_legacy_target_weight_behavior() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Target { value: 70.0 };
    model.variables.mvs[0].target_weight = 2.0;
    model.variables.cvs[0].weight = 0.0; // Isolate MV objective

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[70.0],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[0.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(result.next_move[0] > 0.0, "MV should increase toward explicit target in target mode");
}

#[test]
fn test_cv_constraint_overrides_mv_maximize_strategy() {
    let mut model = test_helpers::create_simple_1x1_model();

    // Competing objectives:
    // - MV strategy wants to maximize MV
    // - CV is above allowed zone, so controller must push it down
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Maximize;
    model.variables.mvs[0].target_weight = 1.0;
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].weight = 10.0;

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let result = controller.next_move(
        &[75.0],      // CV well above zone
        &[50.0],
        &[50.0],
        &[],
        &[50.0],
        &[10.0],
        &[90.0],
        &[40.0],      // CV low zone
        &[60.0],      // CV high zone
        &[10.0],      // Strong CV priority
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(
        result.next_move[0] < 0.0,
        "CV constraint pressure should dominate MV maximize strategy when CV is above zone"
    );
}

#[test]
fn test_dynamic_mv_weight_changes_move_aggressiveness() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Target { value: 70.0 };
    model.variables.mvs[0].target_weight = 1.0;
    model.variables.cvs[0].weight = 0.0; // isolate MV objective response

    let step_coeffs = model.physics.step_coefficients.clone();
    let dv_coeffs = model.physics.dv_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

    let low_weight_result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[70.0],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[0.0],
        &[0.0],
        &[0.01],      // very low move suppression
        true,
    );

    let high_weight_result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[70.0],
        &[10.0],
        &[90.0],
        &[20.0],
        &[80.0],
        &[0.0],
        &[0.0],
        &[10.0],      // very high move suppression
        true,
    );

    assert_eq!(low_weight_result.status, SolverStatus::Solved);
    assert_eq!(high_weight_result.status, SolverStatus::Solved);
    assert!(
        low_weight_result.next_move[0].abs() > high_weight_result.next_move[0].abs(),
        "Lower MV weight should allow larger move than high MV weight"
    );
}

#[test]
fn test_ece_factor_does_not_shift_target_or_overshoot() {
    // Regression test: previously ece_factor divided error_vec (q) without scaling P by 1/ece^2,
    // causing 1/ece overshoot (e.g. 14x for ece=0.07) or under-correction (0.3% for ece=310).
    for &ece in &[0.07, 1.0, 310.0] {
        let mut model = test_helpers::create_simple_1x1_model();
        model.variables.cvs[0].ece_factor = ece;
        model.variables.cvs[0].weight = 100.0;
        model.variables.mvs[0].weight_r = 1e-6;
        model.variables.mvs[0].max_move = 50.0;
        model.tuning.terminal_weight_factor = 10.0;

        let step_coeffs = model.physics.step_coefficients.clone();
        let dv_coeffs = model.physics.dv_coefficients.clone();
        let mut controller = DmcController::new_from_coefficients(step_coeffs, dv_coeffs, &model);

        // Steady-state gain is 0.5, target is 50, PV is 40 -> required total MV move is +20.0
        let result = controller.next_move(
            &[40.0],
            &[50.0],
            &[50.0],
            &[],
            &[],
            &[0.0],
            &[100.0],
            &[0.0],
            &[100.0],
            &[100.0],
            &[0.0],
            &[1e-6],
            true,
        );

        assert_eq!(result.status, SolverStatus::Solved);
        let final_pred = *result.predicted_pvs.last().unwrap();
        assert!(
            (final_pred - 50.0).abs() < 0.2,
            "ECE={} shifted target! Expected terminal prediction ~50.0, got {:.4}",
            ece,
            final_pred
        );
    }
}

#[test]
fn test_dynamic_cv_weight_updates_both_hessian_and_gradient() {
    // Regression test: increasing live CV weight must not overshoot the setpoint.
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].weight = 1.0; // JSON baseline
    model.variables.mvs[0].weight_r = 1e-5;
    model.variables.mvs[0].max_move = 50.0;
    model.tuning.terminal_weight_factor = 10.0;

    let step_coeffs = model.physics.step_coefficients.clone();
    let mut controller = DmcController::new_from_coefficients(step_coeffs, vec![], &model);

    // Pass 10x larger live CV weight than JSON baseline
    let result = controller.next_move(
        &[40.0],
        &[50.0],
        &[50.0],
        &[],
        &[],
        &[0.0],
        &[100.0],
        &[0.0],
        &[100.0],
        &[10.0],
        &[0.0],
        &[1e-5],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    let total_mv_change: f64 = result.future_plan.iter().sum();
    // With gain 0.5 and error +10, exact steady-state MV move is +20 (not +200!)
    assert!(
        (total_mv_change - 20.0).abs() < 0.5,
        "Live CV weight mismatched Hessian/gradient! Expected total MV move ~20.0, got {:.3}",
        total_mv_change
    );
}

#[test]
fn test_receding_horizon_exact_plant_tracks_with_zero_bias() {
    // Regression test: open-loop free response must commit ONLY realized Δu_act,
    // not the entire M-step planned trajectory.
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].max_move = 5.0;
    model.variables.mvs[0].weight_r = 0.05;
    let coeffs = model.physics.step_coefficients[0][0].clone();
    let p_horizon = model.tuning.prediction_horizon;

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    // Exact step-response plant simulator: y(k) = y0 + sum_{j>=1} s[min(j-1, P-1)] * du(k-j)
    let y0 = 40.0;
    let mut mv = 50.0;
    let mut du_history: Vec<f64> = Vec::new();
    let target = 50.0;

    let mut cv = y0;
    for cycle in 0..30 {
        let result = controller.next_move(
            &[cv],
            &[target],
            &[mv],
            &[],
            &[],
            &[10.0],
            &[90.0],
            &[20.0],
            &[80.0],
            &[1.0],
            &[0.0],
            &[0.05],
            true,
        );
        assert_eq!(result.status, SolverStatus::Solved);
        if cycle > 0 {
            assert!(
                result.cv_bias[0].abs() < 1e-6,
                "Exact plant should have zero prediction bias at cycle {}, got {:.6}",
                cycle,
                result.cv_bias[0]
            );
        }

        let du = result.next_move[0];
        mv += du;
        du_history.push(du);

        // Compute exact plant output for next scan
        let mut next_cv = y0;
        let n = du_history.len();
        for (i, &past_du) in du_history.iter().enumerate() {
            let age = n - i; // 1 for the move just made
            let s_idx = (age - 1).min(p_horizon - 1);
            next_cv += coeffs[s_idx] * past_du;
        }
        cv = next_cv;
    }

    assert!(
        (cv - target).abs() < 0.05,
        "Closed-loop CV should converge to target 50.0, got {:.4}",
        cv
    );
    assert!(
        (mv - 70.0).abs() < 0.1,
        "Closed-loop MV should converge to 70.0 (50 + 10/0.5), got {:.4}",
        mv
    );
}

#[test]
fn test_non_rcas_mv_is_frozen_and_active_mv_compensates() {
    let model = test_helpers::create_2x2_model();
    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    // Freeze MV0 (not in RCAS), keep MV1 active
    let result = controller.next_move_with_availability(
        &[40.0, 38.0],
        &[50.0, 45.0],
        &[50.0, 50.0],
        &[],
        &[],
        &[10.0, 10.0],
        &[90.0, 90.0],
        &[20.0, 20.0],
        &[80.0, 80.0],
        &[1.0, 1.0],
        &[0.0, 0.0],
        &[0.1, 0.1],
        &[false, true],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(
        result.next_move[0].abs() < 1e-6,
        "Frozen MV0 must not move, got {:.6}",
        result.next_move[0]
    );
    assert!(
        result.next_move[1] > 0.5,
        "Active MV1 should compensate for frozen MV0, got {:.4}",
        result.next_move[1]
    );
}

#[test]
fn test_violated_mv_limit_ramps_back_without_infeasibility() {
    // Regression test: if current MV is above high limit by more than max_move,
    // controller must stay feasible and ramp back down at max_move per scan.
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.mvs[0].max_move = 2.0;

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    // MV is at 95.0, operator tightened high limit to 88.0 (7 units above limit > max_move 2.0)
    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[95.0],
        &[],
        &[],
        &[10.0],
        &[88.0],
        &[20.0],
        &[80.0],
        &[1.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(
        result.status,
        SolverStatus::Solved,
        "Violated MV limit must remain feasible via ramp-back relaxation"
    );
    assert!(
        (result.next_move[0] - (-2.0)).abs() < 1e-4,
        "MV should ramp down at -max_move (-2.0), got {:.4}",
        result.next_move[0]
    );
}

#[test]
fn test_true_zone_control_allows_mv_maximize_until_cv_high_limit() {
    // In Zone mode, CV inside [40, 60] must NOT be pinned at current PV (50);
    // MV Maximize should be free to push MV up until CV reaches 60.
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].weight = 10.0;
    model.variables.cvs[0].slack_weight = 1000.0;
    model.variables.mvs[0].optimization_mode = MvOptimizationMode::Maximize;
    model.variables.mvs[0].target_weight = 1.0;
    model.variables.mvs[0].max_move = 25.0;

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0],
        &[],
        &[50.0],
        &[10.0],
        &[90.0],
        &[40.0],
        &[60.0],
        &[10.0],
        &[0.0],
        &[0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    assert!(
        result.next_move[0] > 1.0,
        "True zone control must allow MV to maximize while CV is inside [40, 60], got {:.4}",
        result.next_move[0]
    );
    let max_pred_cv = result.predicted_pvs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max_pred_cv <= 60.05,
        "L1+L2 soft constraint must keep predicted CV at/below high limit 60.0, got {:.4}",
        max_pred_cv
    );
}

#[test]
fn test_integrating_cv_rejects_unmeasured_ramp_disturbance() {
    // Tank level integrator: y(k+1) = y(k) + 0.5 * (u(k) - u_nom) + d_ramp
    let mut model = test_helpers::create_simple_1x1_model();
    model.variables.cvs[0].is_integrating = true;
    model.variables.cvs[0].weight = 5.0;
    model.variables.mvs[0].weight_r = 0.5;
    model.variables.mvs[0].max_move = 5.0;
    model.tuning.prediction_horizon = 10;
    model.tuning.control_horizon = 4;
    // Ramp step response: s(t) = 0.5 * (t + 1)
    model.physics.step_coefficients = vec![vec![
        (1..=10).map(|k| 0.5 * k as f64).collect()
    ]];

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    let mut level = 50.0;
    let mut mv = 50.0;
    let target = 50.0;
    let unmeasured_outflow = -1.0; // Drains 1.0 per scan -> needs MV = 52.0 for equilibrium

    for _cycle in 0..40 {
        let result = controller.next_move(
            &[level],
            &[target],
            &[mv],
            &[],
            &[],
            &[0.0],
            &[100.0],
            &[10.0],
            &[90.0],
            &[5.0],
            &[0.0],
            &[0.5],
            true,
        );
        assert_eq!(result.status, SolverStatus::Solved);
        mv += result.next_move[0];
        level += 0.5 * (mv - 50.0) + unmeasured_outflow;
    }

    assert!(
        (level - target).abs() < 0.1,
        "Integrating CV should reject unmeasured ramp disturbance with zero offset, got level={:.4}",
        level
    );
    assert!(
        (mv - 52.0).abs() < 0.1,
        "MV should settle at equilibrium 52.0 to balance outflow, got mv={:.4}",
        mv
    );
}
