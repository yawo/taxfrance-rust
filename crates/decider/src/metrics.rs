//! Calibration metrics and provisional v1 promotion-gate evaluation
//! per `04-specs/parity-evaluation.md`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskEvalSample {
    /// Predicted probability of the chosen/positive label in `[0, 1]`.
    pub probability: f64,
    /// True binary correctness (1.0 = correct, 0.0 = incorrect).
    pub correct: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationReport {
    pub sample_count: usize,
    pub accuracy: f64,
    pub brier_score: f64,
    pub constant_baseline_brier: f64,
    pub log_loss: f64,
    pub ece: f64,
    pub precision_at_threshold: f64,
    pub coverage_at_threshold: f64,
    pub accepted_count: usize,
    pub accepted_correct: usize,
    pub wilson_lower_95: f64,
    pub wilson_upper_95_error: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromotionGateResult {
    pub approved: bool,
    pub reasons: Vec<String>,
    pub metrics: CalibrationReport,
}

pub fn brier_score(samples: &[TaskEvalSample]) -> f64 {
    if samples.is_empty() {
        return f64::NAN;
    }
    let sum: f64 = samples
        .iter()
        .map(|s| {
            let y = if s.correct { 1.0 } else { 0.0 };
            (s.probability - y).powi(2)
        })
        .sum();
    sum / samples.len() as f64
}

pub fn log_loss(samples: &[TaskEvalSample]) -> f64 {
    if samples.is_empty() {
        return f64::NAN;
    }
    let eps = 1e-12_f64;
    let sum: f64 = samples
        .iter()
        .map(|s| {
            let p = s.probability.clamp(eps, 1.0 - eps);
            if s.correct { -p.ln() } else { -(1.0 - p).ln() }
        })
        .sum();
    sum / samples.len() as f64
}

/// Expected Calibration Error over `bins` equal-width buckets on `[0, 1]`.
pub fn expected_calibration_error(samples: &[TaskEvalSample], bins: usize) -> f64 {
    if samples.is_empty() || bins == 0 {
        return f64::NAN;
    }
    let mut counts = vec![0usize; bins];
    let mut conf_sum = vec![0.0_f64; bins];
    let mut acc_sum = vec![0.0_f64; bins];
    for s in samples {
        let p = s.probability.clamp(0.0, 1.0);
        let mut idx = (p * bins as f64) as usize;
        if idx >= bins {
            idx = bins - 1;
        }
        counts[idx] += 1;
        conf_sum[idx] += p;
        if s.correct {
            acc_sum[idx] += 1.0;
        }
    }
    let n = samples.len() as f64;
    let mut ece = 0.0_f64;
    for b in 0..bins {
        if counts[b] > 0 {
            let avg_conf = conf_sum[b] / counts[b] as f64;
            let avg_acc = acc_sum[b] / counts[b] as f64;
            ece += (counts[b] as f64 / n) * (avg_acc - avg_conf).abs();
        }
    }
    ece
}

/// One-sided 95% Wilson lower bound (`z = 1.6448536269514722`).
pub fn wilson_lower_bound_95(successes: usize, total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let z = 1.644_853_626_951_472_2_f64;
    let n = total as f64;
    let phat = successes as f64 / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = phat + z2 / (2.0 * n);
    let half = z * ((phat * (1.0 - phat) + z2 / (4.0 * n)) / n).sqrt();
    ((center - half) / denom).clamp(0.0, 1.0)
}

/// One-sided 95% Wilson upper bound for error rates (`z = 1.6448536269514722`).
pub fn wilson_upper_bound_95(failures: usize, total: usize) -> f64 {
    if total == 0 {
        return 1.0;
    }
    let z = 1.644_853_626_951_472_2_f64;
    let n = total as f64;
    let phat = failures as f64 / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = phat + z2 / (2.0 * n);
    let half = z * ((phat * (1.0 - phat) + z2 / (4.0 * n)) / n).sqrt();
    ((center + half) / denom).clamp(0.0, 1.0)
}

/// Evaluate provisional v1 promotion gate for target/relation auto-accept:
/// - precision >= 0.99
/// - one-sided 95% LCB >= 0.97
/// - ECE <= 0.05
pub fn evaluate_target_relation_gate(
    samples: &[TaskEvalSample],
    threshold: f64,
) -> PromotionGateResult {
    let accepted: Vec<&TaskEvalSample> = samples
        .iter()
        .filter(|s| s.probability >= threshold)
        .collect();
    let accepted_count = accepted.len();
    let accepted_correct = accepted.iter().filter(|s| s.correct).count();
    let precision = if accepted_count > 0 {
        accepted_correct as f64 / accepted_count as f64
    } else {
        0.0
    };
    let coverage = if samples.is_empty() {
        0.0
    } else {
        accepted_count as f64 / samples.len() as f64
    };
    let accuracy = if samples.is_empty() {
        0.0
    } else {
        samples.iter().filter(|s| s.correct).count() as f64 / samples.len() as f64
    };
    let constant_baseline_brier = accuracy * (1.0 - accuracy);
    let ece = expected_calibration_error(samples, 10);
    let lcb = wilson_lower_bound_95(accepted_correct, accepted_count);
    let ucb_err = wilson_upper_bound_95(accepted_count - accepted_correct, accepted_count);

    let mut reasons = Vec::new();
    if accepted_count == 0 {
        reasons.push("no accepted samples at threshold".to_owned());
    }
    if precision < 0.99 {
        reasons.push(format!("precision {precision:.4} < 0.99 floor"));
    }
    if lcb < 0.97 {
        reasons.push(format!("one-sided 95% LCB {lcb:.4} < 0.97 floor"));
    }
    if !ece.is_finite() || ece > 0.05 {
        reasons.push(format!("ECE {ece:.4} > 0.05 floor"));
    }

    PromotionGateResult {
        approved: reasons.is_empty(),
        reasons,
        metrics: CalibrationReport {
            sample_count: samples.len(),
            accuracy,
            brier_score: brier_score(samples),
            constant_baseline_brier,
            log_loss: log_loss(samples),
            ece,
            precision_at_threshold: precision,
            coverage_at_threshold: coverage,
            accepted_count,
            accepted_correct,
            wilson_lower_95: lcb,
            wilson_upper_95_error: ucb_err,
        },
    }
}
