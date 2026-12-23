// src/modelloader.rs
// Non-parametric step-response model validation and loader for `apc_engine`.
// Parametric FOPDT curves are materialized to step-response coefficients offline in `model_studio`.

use crate::config::UnifiedModel;
use anyhow::{anyhow, Result};

/// Validate and load a non-parametric step-response model.
/// Returns `(mv_coefficients, dv_coefficients)` indexed as `[cv_idx][input_idx][time_step]`.
pub fn load_stepresponse_model(
    model: &UnifiedModel,
) -> Result<(Vec<Vec<Vec<f64>>>, Vec<Vec<Vec<f64>>>)> {
    if model.metadata.model_type != "step_response" {
        return Err(anyhow!(
            "Model type must be 'step_response', got: '{}'",
            model.metadata.model_type
        ));
    }

    let num_cv = model.variables.cvs.len();
    let num_mv = model.variables.mvs.len();
    let p_horizon = model.tuning.prediction_horizon;

    if model.physics.step_coefficients.len() != num_cv {
        return Err(anyhow!(
            "Step coefficients CV count mismatch: expected {}, got {}",
            num_cv,
            model.physics.step_coefficients.len()
        ));
    }

    for (cv_idx, cv_row) in model.physics.step_coefficients.iter().enumerate() {
        if cv_row.len() != num_mv {
            return Err(anyhow!(
                "Step coefficients MV count mismatch at CV {}: expected {}, got {}",
                cv_idx,
                num_mv,
                cv_row.len()
            ));
        }

        for (mv_idx, coeffs) in cv_row.iter().enumerate() {
            if coeffs.len() != p_horizon {
                return Err(anyhow!(
                    "Step coefficient length mismatch at CV {} MV {}: expected {}, got {}",
                    cv_idx,
                    mv_idx,
                    p_horizon,
                    coeffs.len()
                ));
            }
        }
    }

    let num_dv = model.variables.dvs.len();
    if !model.physics.dv_coefficients.is_empty() {
        if model.physics.dv_coefficients.len() != num_cv {
            return Err(anyhow!(
                "DV coefficients CV count mismatch: expected {}, got {}",
                num_cv,
                model.physics.dv_coefficients.len()
            ));
        }

        for (cv_idx, cv_row) in model.physics.dv_coefficients.iter().enumerate() {
            if cv_row.len() != num_dv {
                return Err(anyhow!(
                    "DV coefficients DV count mismatch at CV {}: expected {}, got {}",
                    cv_idx,
                    num_dv,
                    cv_row.len()
                ));
            }

            for (dv_idx, coeffs) in cv_row.iter().enumerate() {
                if coeffs.len() != p_horizon {
                    return Err(anyhow!(
                        "DV coefficient length mismatch at CV {} DV {}: expected {}, got {}",
                        cv_idx,
                        dv_idx,
                        p_horizon,
                        coeffs.len()
                    ));
                }
            }
        }

        println!(
            "✅ Validated DV coefficients: {} CVs × {} DVs × {} steps",
            num_cv, num_dv, p_horizon
        );
    }

    Ok((
        model.physics.step_coefficients.clone(),
        model.physics.dv_coefficients.clone(),
    ))
}
