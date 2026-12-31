// src/interlocks.rs
//
// Phase-0 Operational Permissives & Interlock Evaluator shared by `apc_engine`
// (live OPC UA scan loop) and `model_studio` (interactive Dynamic Simulator).

use crate::config::{
    ClauseCombinator, InterlockAction, InterlockClause, InterlockField, InterlockOperator,
    InterlockRule, InterlockScope,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Snapshot of live tag values provided to the Phase-0 interlock evaluator each scan.
#[derive(Debug, Clone, Default)]
pub struct InterlockSnapshot {
    /// Map of `(tag_name, field)` -> `Option<f64>` (`None` or non-finite = Bad Quality).
    values: HashMap<(String, u8), Option<f64>>,
}

fn field_key(f: InterlockField) -> u8 {
    match f {
        InterlockField::Pv => 0,
        InterlockField::Sp => 1,
        InterlockField::Op => 2,
        InterlockField::Mode => 3,
        InterlockField::Value => 4,
    }
}

impl InterlockSnapshot {
    pub fn insert(&mut self, tag: &str, field: InterlockField, val: Option<f64>) {
        let clean = val.filter(|v| v.is_finite());
        self.values.insert((tag.to_string(), field_key(field)), clean);
    }

    pub fn get(&self, tag: &str, field: InterlockField) -> Option<f64> {
        if let Some(&v) = self.values.get(&(tag.to_string(), field_key(field))) {
            return v;
        }
        // Fallback: allow PermissiveTag (`Value`) to also match `Pv` or vice versa
        match field {
            InterlockField::Value => self
                .values
                .get(&(tag.to_string(), field_key(InterlockField::Pv)))
                .copied()
                .flatten(),
            InterlockField::Pv => self
                .values
                .get(&(tag.to_string(), field_key(InterlockField::Value)))
                .copied()
                .flatten(),
            _ => None,
        }
    }

    fn eval_clause(&self, clause: &InterlockClause) -> bool {
        let tag = clause.tag.trim();
        if tag.is_empty() {
            return false;
        }
        let val = self.get(tag, clause.field);
        match clause.operator {
            InterlockOperator::IsBadQuality => val.is_none(),
            InterlockOperator::Lt => val.map(|v| v < clause.threshold).unwrap_or(false),
            InterlockOperator::Le => val.map(|v| v <= clause.threshold).unwrap_or(false),
            InterlockOperator::Gt => val.map(|v| v > clause.threshold).unwrap_or(false),
            InterlockOperator::Ge => val.map(|v| v >= clause.threshold).unwrap_or(false),
            InterlockOperator::Eq => val
                .map(|v| (v - clause.threshold).abs() <= 1e-6)
                .unwrap_or(false),
            InterlockOperator::Ne => val
                .map(|v| (v - clause.threshold).abs() > 1e-6)
                .unwrap_or(false),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct RuleRuntimeState {
    on_elapsed_sec: f64,
    clear_elapsed_sec: f64,
    tripped: bool,
    latched_hold: bool,
}

/// Live status snapshot of a single interlock rule (serialized to `<Ctrl>:InterlockStatus` JSON for HMI).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterlockRuleStatus {
    pub name: String,
    pub enabled: bool,
    pub scope: String,
    pub target: String,
    pub action: String,
    pub condition_summary: String,
    pub condition_true: bool,
    pub tripped: bool,
    pub latched: bool,
    pub latched_hold: bool,
    pub on_delay_sec: f64,
    pub on_elapsed_sec: f64,
    pub clear_delay_sec: f64,
    pub clear_elapsed_sec: f64,
    pub why_off: String,
}

/// Result of evaluating all Phase-0 interlocks for one scan.
#[derive(Debug, Clone, Default)]
pub struct InterlockOutcome {
    pub active_count: i32,
    pub shed_to_off: Option<String>,
    pub drop_to_open_loop: Option<String>,
    pub mv_freeze: HashMap<String, Vec<String>>,
    pub mv_clamp_high: HashMap<String, Vec<String>>,
    pub mv_clamp_low: HashMap<String, Vec<String>>,
    pub cv_disable: HashMap<String, Vec<String>>,
    pub cv_freeze_bias: HashMap<String, Vec<String>>,
    pub statuses: Vec<InterlockRuleStatus>,
}

impl InterlockOutcome {
    pub fn statuses_json(&self) -> String {
        serde_json::to_string(&self.statuses).unwrap_or_else(|_| "[]".to_string())
    }
}

fn format_clause(c: &InterlockClause) -> String {
    if c.operator == InterlockOperator::IsBadQuality {
        format!("{}:{} {}", c.tag, c.field.label(), c.operator.label())
    } else {
        format!(
            "{}:{} {} {:.4}",
            c.tag,
            c.field.label(),
            c.operator.label(),
            c.threshold
        )
    }
}

pub struct InterlockEngine {
    rules: Vec<InterlockRule>,
    states: Vec<RuleRuntimeState>,
}

impl InterlockEngine {
    pub fn new(rules: Vec<InterlockRule>) -> Self {
        let n = rules.len();
        Self {
            rules,
            states: vec![RuleRuntimeState::default(); n],
        }
    }

    #[allow(dead_code)]
    pub fn rules(&self) -> &[InterlockRule] {
        &self.rules
    }

    #[allow(dead_code)]
    pub fn sync_rules(&mut self, rules: Vec<InterlockRule>) {
        if self.rules == rules {
            return;
        }
        let n = rules.len();
        self.rules = rules;
        self.states = vec![RuleRuntimeState::default(); n];
    }

    #[allow(dead_code)]
    pub fn reset_all(&mut self) {
        for s in &mut self.states {
            *s = RuleRuntimeState::default();
        }
    }

    /// Evaluate all rules for a scan of length `dt_sec`.
    /// When `reset_latched` is true, any latched rule whose raw condition is currently false clears immediately.
    pub fn evaluate(
        &mut self,
        dt_sec: f64,
        snapshot: &InterlockSnapshot,
        reset_latched: bool,
    ) -> InterlockOutcome {
        let dt = dt_sec.max(0.0);
        let mut out = InterlockOutcome::default();

        for (rule, st) in self.rules.iter().zip(self.states.iter_mut()) {
            let mut cond_summary = format_clause(&rule.condition);
            if let (Some(comb), Some(sec)) = (rule.secondary_combinator, &rule.secondary_condition) {
                if !sec.tag.trim().is_empty() {
                    cond_summary = format!(
                        "{} {} {}",
                        cond_summary,
                        comb.label(),
                        format_clause(sec)
                    );
                }
            }

            if !rule.enabled {
                *st = RuleRuntimeState::default();
                out.statuses.push(InterlockRuleStatus {
                    name: rule.name.clone(),
                    enabled: false,
                    scope: rule.scope.label().to_string(),
                    target: rule.target.clone(),
                    action: rule.action.label().to_string(),
                    condition_summary: cond_summary,
                    condition_true: false,
                    tripped: false,
                    latched: rule.latched,
                    latched_hold: false,
                    on_delay_sec: rule.on_delay_sec.max(0.0),
                    on_elapsed_sec: 0.0,
                    clear_delay_sec: rule.clear_delay_sec.max(0.0),
                    clear_elapsed_sec: 0.0,
                    why_off: rule.effective_why_off(),
                });
                continue;
            }

            let primary_true = snapshot.eval_clause(&rule.condition);
            let cond_true = match (rule.secondary_combinator, &rule.secondary_condition) {
                (Some(ClauseCombinator::And), Some(sec)) if !sec.tag.trim().is_empty() => {
                    primary_true && snapshot.eval_clause(sec)
                }
                (Some(ClauseCombinator::Or), Some(sec)) if !sec.tag.trim().is_empty() => {
                    primary_true || snapshot.eval_clause(sec)
                }
                _ => primary_true,
            };

            let on_delay = rule.on_delay_sec.max(0.0);
            let clear_delay = rule.clear_delay_sec.max(0.0);

            if cond_true {
                st.clear_elapsed_sec = 0.0;
                if !st.tripped {
                    if on_delay <= 1e-9 {
                        st.tripped = true;
                        st.on_elapsed_sec = 0.0;
                    } else {
                        st.on_elapsed_sec += dt;
                        if st.on_elapsed_sec + 1e-9 >= on_delay {
                            st.tripped = true;
                        }
                    }
                }
                if st.tripped && rule.latched {
                    st.latched_hold = true;
                }
            } else {
                st.on_elapsed_sec = 0.0;
                if st.tripped {
                    if rule.latched {
                        if reset_latched {
                            st.tripped = false;
                            st.latched_hold = false;
                            st.clear_elapsed_sec = 0.0;
                        } else {
                            st.latched_hold = true;
                        }
                    } else if clear_delay <= 1e-9 {
                        st.tripped = false;
                        st.clear_elapsed_sec = 0.0;
                    } else {
                        st.clear_elapsed_sec += dt;
                        if st.clear_elapsed_sec + 1e-9 >= clear_delay {
                            st.tripped = false;
                            st.clear_elapsed_sec = 0.0;
                        }
                    }
                }
            }

            let why = rule.effective_why_off();
            if st.tripped {
                out.active_count += 1;
                match (rule.scope, rule.action) {
                    (InterlockScope::Controller, InterlockAction::ShedToOff) => {
                        if out.shed_to_off.is_none() {
                            out.shed_to_off = Some(why.clone());
                        }
                    }
                    (InterlockScope::Controller, InterlockAction::DropToOpenLoop) => {
                        if out.drop_to_open_loop.is_none() {
                            out.drop_to_open_loop = Some(why.clone());
                        }
                    }
                    (InterlockScope::Mv, InterlockAction::FreezeMv) => {
                        out.mv_freeze.entry(rule.target.clone()).or_default().push(why.clone());
                    }
                    (InterlockScope::Mv, InterlockAction::ClampMvHigh) => {
                        out.mv_clamp_high.entry(rule.target.clone()).or_default().push(why.clone());
                    }
                    (InterlockScope::Mv, InterlockAction::ClampMvLow) => {
                        out.mv_clamp_low.entry(rule.target.clone()).or_default().push(why.clone());
                    }
                    (InterlockScope::Cv, InterlockAction::DisableCv) => {
                        out.cv_disable.entry(rule.target.clone()).or_default().push(why.clone());
                    }
                    (InterlockScope::Cv, InterlockAction::FreezeCvBias) => {
                        out.cv_freeze_bias.entry(rule.target.clone()).or_default().push(why.clone());
                    }
                    _ => {}
                }
            }

            out.statuses.push(InterlockRuleStatus {
                name: rule.name.clone(),
                enabled: true,
                scope: rule.scope.label().to_string(),
                target: rule.target.clone(),
                action: rule.action.label().to_string(),
                condition_summary: cond_summary,
                condition_true: cond_true,
                tripped: st.tripped,
                latched: rule.latched,
                latched_hold: st.latched_hold,
                on_delay_sec: on_delay,
                on_elapsed_sec: st.on_elapsed_sec,
                clear_delay_sec: clear_delay,
                clear_elapsed_sec: st.clear_elapsed_sec,
                why_off: why,
            });
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interlock_on_delay_clear_delay_and_latch_reset() {
        let rules = vec![
            // Delayed auto-clear Controller shed
            InterlockRule {
                name: "Low Feed Turndown".to_string(),
                enabled: true,
                condition: InterlockClause {
                    tag: "FI_FEED".to_string(),
                    field: InterlockField::Pv,
                    operator: InterlockOperator::Lt,
                    threshold: 40.0,
                },
                secondary_combinator: None,
                secondary_condition: None,
                scope: InterlockScope::Controller,
                target: String::new(),
                action: InterlockAction::DropToOpenLoop,
                on_delay_sec: 20.0,
                clear_delay_sec: 10.0,
                latched: false,
                why_off_message: "Feed below turndown".to_string(),
            },
            // Latched MV freeze on external permissive == 0
            InterlockRule {
                name: "Pump Permissive Lost".to_string(),
                enabled: true,
                condition: InterlockClause {
                    tag: "PUMP_PERM".to_string(),
                    field: InterlockField::Value,
                    operator: InterlockOperator::Eq,
                    threshold: 0.0,
                },
                secondary_combinator: None,
                secondary_condition: None,
                scope: InterlockScope::Mv,
                target: "FC_REFLUX_SP".to_string(),
                action: InterlockAction::FreezeMv,
                on_delay_sec: 0.0,
                clear_delay_sec: 0.0,
                latched: true,
                why_off_message: "Reflux pump permissive lost".to_string(),
            },
            // Immediate CV bias freeze when GC calibrating
            InterlockRule {
                name: "GC Calibrating".to_string(),
                enabled: true,
                condition: InterlockClause {
                    tag: "GC_CAL".to_string(),
                    field: InterlockField::Value,
                    operator: InterlockOperator::Ne,
                    threshold: 0.0,
                },
                secondary_combinator: None,
                secondary_condition: None,
                scope: InterlockScope::Cv,
                target: "AI_TOP_C4".to_string(),
                action: InterlockAction::FreezeCvBias,
                on_delay_sec: 0.0,
                clear_delay_sec: 0.0,
                latched: false,
                why_off_message: "GC calibration active".to_string(),
            },
        ];

        let mut eng = InterlockEngine::new(rules);

        // Scan 1 (t=10s): feed=35 (<40, on_delay=20s -> not yet tripped), PUMP_PERM=0 (latches), GC_CAL=1 (trips)
        let mut snap = InterlockSnapshot::default();
        snap.insert("FI_FEED", InterlockField::Pv, Some(35.0));
        snap.insert("PUMP_PERM", InterlockField::Value, Some(0.0));
        snap.insert("GC_CAL", InterlockField::Value, Some(1.0));

        let o1 = eng.evaluate(10.0, &snap, false);
        assert!(o1.drop_to_open_loop.is_none(), "on_delay not elapsed yet");
        assert!(o1.mv_freeze.contains_key("FC_REFLUX_SP"));
        assert!(o1.cv_freeze_bias.contains_key("AI_TOP_C4"));
        assert_eq!(o1.active_count, 2);

        // Scan 2 (t=20s): on_delay reaches 20s -> Controller drop trips
        let o2 = eng.evaluate(10.0, &snap, false);
        assert_eq!(o2.drop_to_open_loop.as_deref(), Some("Feed below turndown"));
        assert_eq!(o2.active_count, 3);

        // Scan 3 (t=30s): all conditions recover -> GC_CAL clears immediately, Feed clears after 10s, PUMP_PERM stays latched!
        let mut healthy = InterlockSnapshot::default();
        healthy.insert("FI_FEED", InterlockField::Pv, Some(60.0));
        healthy.insert("PUMP_PERM", InterlockField::Value, Some(1.0));
        healthy.insert("GC_CAL", InterlockField::Value, Some(0.0));

        let o3 = eng.evaluate(10.0, &healthy, false);
        assert!(o3.drop_to_open_loop.is_none(), "Feed clear_delay=10s elapsed");
        assert!(!o3.cv_freeze_bias.contains_key("AI_TOP_C4"));
        assert!(o3.mv_freeze.contains_key("FC_REFLUX_SP"), "Latched MV freeze must hold until reset");
        assert_eq!(o3.active_count, 1);

        // Scan 4: Operator triggers Reset Latched -> clears cleanly
        let o4 = eng.evaluate(10.0, &healthy, true);
        assert_eq!(o4.active_count, 0);
        assert!(o4.mv_freeze.is_empty());
    }
}
