// Integration tests for modelloader.rs (pure step-response schema)
use authrity_apc_engine::modelloader::load_stepresponse_model;

mod test_helpers;

#[test]
fn test_load_stepresponse_model_success() {
    let model = test_helpers::create_simple_1x1_model();
    let result = load_stepresponse_model(&model);

    assert!(result.is_ok(), "Should successfully load step response model: {:?}", result.err());

    let (mv_coeffs, dv_coeffs) = result.unwrap();
    assert_eq!(mv_coeffs.len(), 1, "Should have 1 CV");
    assert_eq!(mv_coeffs[0].len(), 1, "CV1 should have 1 MV");
    assert_eq!(dv_coeffs.len(), 0, "Should have no DVs");
    assert_eq!(mv_coeffs[0][0][0], 0.0);

    println!("✓ Step response model loaded: 1 CV × 1 MV × {} steps", mv_coeffs[0][0].len());
}

#[test]
fn test_stepresponse_model_wrong_type() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.metadata.model_type = "parametric".to_string();

    let result = load_stepresponse_model(&model);
    assert!(result.is_err(), "Should reject wrong model type");
    assert!(result.unwrap_err().to_string().contains("step_response"));
}

#[test]
fn test_stepresponse_wrong_cv_count() {
    let mut model = test_helpers::create_simple_1x1_model();
    let new_cv = model.variables.cvs[0].clone();
    model.variables.cvs.push(new_cv);

    let result = load_stepresponse_model(&model);
    assert!(result.is_err(), "Should reject CV count mismatch");
    assert!(result.unwrap_err().to_string().contains("CV count mismatch"));
}

#[test]
fn test_stepresponse_wrong_mv_count() {
    let mut model = test_helpers::create_simple_1x1_model();
    let new_mv = model.variables.mvs[0].clone();
    model.variables.mvs.push(new_mv);

    let result = load_stepresponse_model(&model);
    assert!(result.is_err(), "Should reject MV count mismatch");
    assert!(result.unwrap_err().to_string().contains("MV count mismatch"));
}

#[test]
fn test_stepresponse_wrong_horizon_length() {
    let mut model = test_helpers::create_simple_1x1_model();
    model.tuning.prediction_horizon = 15;

    let result = load_stepresponse_model(&model);
    assert!(result.is_err(), "Should reject horizon length mismatch");
    assert!(result.unwrap_err().to_string().contains("length mismatch"));
}

#[test]
fn test_stepresponse_with_dv_coefficients() {
    let model = test_helpers::create_model_with_dv();

    let result = load_stepresponse_model(&model);
    assert!(result.is_ok(), "Should successfully load model with DVs: {:?}", result.err());

    let (_mv_coeffs, dv_coeffs_out) = result.unwrap();
    assert_eq!(dv_coeffs_out.len(), 1, "Should have 1 CV");
    assert_eq!(dv_coeffs_out[0].len(), 1, "CV1 should have 1 DV");

    println!("✓ Step response model with DVs loaded: 1 CV × 1 MV × 1 DV × {} steps", dv_coeffs_out[0][0].len());
}

#[test]
fn test_stepresponse_dv_dimension_mismatch() {
    let mut model = test_helpers::create_model_with_dv();
    model.physics.dv_coefficients[0][0].pop(); // Horizon mismatch on DV curve

    let result = load_stepresponse_model(&model);
    assert!(result.is_err(), "Should reject DV horizon length mismatch");
    assert!(result.unwrap_err().to_string().contains("DV"));
}
