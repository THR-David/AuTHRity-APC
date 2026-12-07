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

#[test]
fn test_cv_rank_strictly_protects_rank_1_over_rank_2_on_conflict() {
    // 2 CVs, 1 MV (under-actuated conflict):
    // Both CVs have gain +1.0 from MV1, currently at PV = 50, MV = 50.
    // CV0 (Rank 1, safety high limit) must stay <= 45 (needs Δu <= -5).
    // CV1 (Rank 2, softer low limit) wants >= 55 (needs Δu >= +5).
    // Strict lexicographic ranking MUST satisfy Rank 1 (CV0 <= 45) completely,
    // letting Rank 2 (CV1) absorb the unavoidable violation.
    let mut model = test_helpers::create_2x2_model();
    model.variables.mvs.truncate(1); // 2 CVs, 1 MV
    model.variables.mvs[0].max_move = 20.0;
    model.variables.mvs[0].limits.low = 0.0;
    model.variables.mvs[0].limits.high = 100.0;

    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].rank = 1; // Safety / highest priority
    model.variables.cvs[0].ece_high = Some(1.0);
    model.variables.cvs[0].ece_low = Some(1.0);

    model.variables.cvs[1].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[1].rank = 2; // Lower priority
    model.variables.cvs[1].ece_high = Some(1.0);
    model.variables.cvs[1].ece_low = Some(1.0);

    model.physics.step_coefficients = vec![
        vec![vec![0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]],
        vec![vec![0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]],
    ];

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    let result = controller.next_move(
        &[50.0, 50.0],
        &[40.0, 60.0],
        &[50.0],
        &[],
        &[],
        &[0.0],
        &[100.0],
        &[0.0, 55.0],  // CV1 wants >= 55
        &[45.0, 100.0], // CV0 MUST stay <= 45
        &[1.0, 1.0],
        &[0.0, 0.0],
        &[0.05],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    // Stage 1 LP must satisfy Rank 1 (CV0 <= 45.0) exactly!
    assert!(
        result.cv_ss_targets[0] <= 45.01,
        "Rank 1 CV0 must be strictly satisfied (<= 45.0), got ss_target={:.4}",
        result.cv_ss_targets[0]
    );
    assert!(
        result.mv_ss_targets[0] <= 45.01,
        "MV steady-state target must drop to <= 45.0 to protect Rank 1 CV0, got {:.4}",
        result.mv_ss_targets[0]
    );
    assert!(
        result.next_move[0] < -1.0,
        "MV must move downward to protect Rank 1 CV0, got {:.4}",
        result.next_move[0]
    );
}

#[test]
fn test_asymmetric_ece_high_low_governs_same_rank_conflict() {
    // 2 CVs in the SAME Rank (Rank 1), 1 MV with gain +1.0 to both:
    // Both start at PV = 50.
    // CV0 violates HIGH limit (max = 45, ece_high = 0.5 -> very tight upper limit!).
    // CV1 violates LOW limit (min = 55, ece_low = 2.0 -> 4x more tolerant lower limit!).
    // Because both are Rank 1, ECE_high(0.5) vs ECE_low(2.0) must keep CV0 much closer
    // to 45 than CV1 is to 55.
    let mut model = test_helpers::create_2x2_model();
    model.variables.mvs.truncate(1);
    model.variables.mvs[0].max_move = 20.0;

    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].rank = 1;
    model.variables.cvs[0].ece_high = Some(0.5);
    model.variables.cvs[0].ece_low = Some(5.0);

    model.variables.cvs[1].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[1].rank = 1;
    model.variables.cvs[1].ece_high = Some(5.0);
    model.variables.cvs[1].ece_low = Some(2.0);

    model.physics.step_coefficients = vec![
        vec![vec![0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]],
        vec![vec![0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]],
    ];

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    let result = controller.next_move(
        &[50.0, 50.0],
        &[45.0, 55.0],
        &[50.0],
        &[],
        &[],
        &[0.0],
        &[100.0],
        &[0.0, 55.0],
        &[45.0, 100.0],
        &[1.0, 1.0],
        &[0.0, 0.0],
        &[0.05],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    let cv0_high_violation = (result.cv_ss_targets[0] - 45.0).max(0.0);
    let cv1_low_violation = (55.0 - result.cv_ss_targets[1]).max(0.0);
    assert!(
        cv0_high_violation * 4.0 < cv1_low_violation,
        "Tighter ECE_high (0.5) must protect CV0 much harder than looser ECE_low (2.0): cv0_viol={:.4}, cv1_viol={:.4}",
        cv0_high_violation,
        cv1_low_violation
    );
}

#[test]
fn test_lp_cost_economic_optimization_finds_optimal_constraint_vertex() {
    // Classic industrial LP optimization:
    // 2 MVs (MV0 = Feed with lp_cost = -10.0 maximize; MV1 = Steam with lp_cost = +2.0 minimize)
    // 1 Zone CV (Quality/Duty) in [0, 60], gain = [+1.0, -0.5] from [MV0, MV1].
    // Currently MV0 = 50, MV1 = 40, CV = 50 (headroom = 10 to CV high limit 60).
    // With MV0 in [10, 90] and MV1 in [10, 90]:
    // Increasing Feed by +1 earns $10, and offsetting its CV rise takes +2 Steam costing $4 -> net profit +$6/unit!
    // Optimal LP vertex: push Feed (MV0) ALL the way to its high limit 90 (Δu0 = +40),
    // and raise Steam (MV1) just enough to keep CV at 60: 50 + 40 - 0.5*Δu1 = 60 => Δu1 = +60 => MV1 = 90 (capped), wait:
    // At MV1 high = 90 (Δu1_max = +50): 50 + Δu0 - 0.5*50 <= 60 => Δu0 <= 35 => MV0 = 85, MV1 = 90, CV = 60!
    let mut model = test_helpers::create_2x2_model();
    model.variables.cvs.truncate(1);
    model.variables.cvs[0].optimization_mode = OptimizationMode::Zone;
    model.variables.cvs[0].rank = 1;
    model.variables.cvs[0].ece_high = Some(1.0);
    model.variables.cvs[0].ece_low = Some(1.0);

    model.variables.mvs[0].lp_cost = -10.0; // Maximize Feed ($10/unit profit)
    model.variables.mvs[0].max_move = 10.0;
    model.variables.mvs[1].lp_cost = 2.0;   // Minimize Steam ($2/unit cost)
    model.variables.mvs[1].max_move = 10.0;

    model.physics.step_coefficients = vec![vec![
        vec![0.5, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],     // CV <- Feed (+1.0)
        vec![-0.25, -0.4, -0.5, -0.5, -0.5, -0.5, -0.5, -0.5, -0.5, -0.5], // CV <- Steam (-0.5)
    ]];

    let mut controller = DmcController::new_from_coefficients(
        model.physics.step_coefficients.clone(),
        vec![],
        &model,
    );

    let result = controller.next_move(
        &[50.0],
        &[50.0],
        &[50.0, 40.0],
        &[],
        &[],
        &[10.0, 10.0],
        &[90.0, 90.0],
        &[0.0],
        &[60.0],
        &[1.0],
        &[0.0],
        &[0.1, 0.1],
        true,
    );

    assert_eq!(result.status, SolverStatus::Solved);
    // Exact LP optimum: MV0 = 85.0, MV1 = 90.0, CV = 60.0
    assert!(
        (result.mv_ss_targets[0] - 85.0).abs() < 0.2,
        "Expected LP optimal Feed (MV0) = 85.0, got {:.3}",
        result.mv_ss_targets[0]
    );
    assert!(
        (result.mv_ss_targets[1] - 90.0).abs() < 0.2,
        "Expected LP optimal Steam (MV1) = 90.0, got {:.3}",
        result.mv_ss_targets[1]
    );
    assert!(
        (result.cv_ss_targets[0] - 60.0).abs() < 0.1,
        "Expected LP to ride CV high limit 60.0, got {:.3}",
        result.cv_ss_targets[0]
    );
    assert!(result.next_move[0] > 0.0, "Feed MV should move upward toward LP target");
    assert!(result.next_move[1] > 0.0, "Steam MV should move upward to open CV constraint headroom for Feed");
}

#[test]
fn test_bias_filter_stabilizes_severe_gain_mismatch() {
    // Earlier simulation showed 2.5x gain mismatch with aggressive tuning (alpha=0, R=0.01)
    // caused bang-bang oscillation when bias_filter = 1.0.
    // With bias_filter = 0.25, the observer damps mismatch cleanly with zero bang-bang flips!
    let mut model = test_helpers::create_simple_1x1_model();
    model.metadata.model_type = "parametric".to_string();
    model.tuning.prediction_horizon = 20;
    model.tuning.control_horizon = 10;
    model.tuning.sample_time = 10.0;
    model.variables.cvs[0].alpha = 0.0;
    model.variables.cvs[0].bias_filter = 0.25;
    model.variables.mvs[0].weight_r = 0.01;
    model.variables.mvs[0].max_move = 1.0;
    model.variables.mvs[0].limits.low = -15.0;
    model.variables.mvs[0].limits.high = 15.0;
    model.variables.cvs[0].limits.low = -10.0;
    model.variables.cvs[0].limits.high = 10.0;
    model.physics.gain = vec![vec![-1.2]];
    model.physics.tau = vec![vec![80.0]];
    model.physics.dead_time = vec![vec![20.0]];

    let coeffs = authrity_apc_engine::modelloader::load_parametric_model(&model).unwrap();
    let mut controller = DmcController::new_from_coefficients(coeffs, vec![], &model);

    // Plant has 2.5x larger gain (-3.0 vs model -1.2)
    let mut state = 0.0f64;
    let mut delay = vec![0.0f64; 2];
    let mut mv = 0.0f64;
    let mut cv = 0.0f64;
    let mut prev_du = 0.0f64;
    let mut bang_bang_flips = 0usize;

    for k in 0..300 {
        let dist = 2.0 * (2.0 * std::f64::consts::PI * (k as f64) / 120.0).sin();
        let res = controller.next_move(
            &[cv], &[0.0], &[mv], &[], &[],
            &[-15.0], &[15.0], &[-10.0], &[10.0],
            &[1.0], &[0.0], &[0.01], true,
        );
        assert_eq!(res.status, SolverStatus::Solved);
        let du = res.next_move[0];
        if k > 50 && prev_du * du < 0.0 && du.abs() > 0.9 && prev_du.abs() > 0.9 {
            bang_bang_flips += 1;
        }
        prev_du = du;
        mv += du;
        delay.push(mv);
        let delayed = delay.remove(0);
        let a = 1.0 - (-10.0f64 / 80.0).exp();
        state += a * (-3.0 * delayed - state);
        cv = state + dist;
    }

    assert_eq!(
        bang_bang_flips, 0,
        "Bias filter (0.25) should prevent bang-bang oscillation under 2.5x gain mismatch"
    );
}
