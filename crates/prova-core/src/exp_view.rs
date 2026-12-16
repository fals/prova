//! What `exp status`, `exp trials` and `exp list` show (ADR 0039): every
//! metric of a comparison with its role and medians, tested only once the
//! comparison is decided (no p to stop early on, ADR 0007).

use rusqlite::params;
use schemars::JsonSchema;
use serde::Serialize;

use crate::experiment::{self, Better, Experiment, Result};
use crate::stats;
use crate::store::Store;

/// Why a metric is in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The protocol's metric: it decides the verdict.
    Primary,
    /// Must not get worse: a regression rejects.
    Guardrail,
    /// Printed by the workload, not part of the verdict.
    Secondary,
}

/// One metric of a comparison, from its scored trials (warmups and failed
/// trials left out).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct MetricRow {
    pub metric: String,
    /// As the workload or benchmark tool reported it (`ns`, `bytes`, ...).
    pub unit: Option<String>,
    pub role: Role,
    /// Which direction is better; none for a secondary metric.
    pub better: Option<Better>,
    pub n_baseline: usize,
    pub n_candidate: usize,
    pub baseline_median: Option<f64>,
    pub candidate_median: Option<f64>,
    /// Median absolute deviation of each arm.
    pub baseline_mad: Option<f64>,
    pub candidate_mad: Option<f64>,
    /// Relative change of the medians, candidate against baseline
    /// (-0.25: a quarter lower; lower is better or worse as `better` says).
    /// None when the baseline median is 0: see `difference`.
    pub change: Option<f64>,
    /// Candidate median minus baseline median, in the metric's unit.
    pub difference: Option<f64>,
    /// The rank test, only for a decided comparison (ADR 0039 §2).
    pub test: Option<MetricTest>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct MetricTest {
    /// Mann-Whitney p, not adjusted.
    pub p: f64,
    /// Holm-adjusted p: the primary metric's, the one its verdict used.
    pub p_adjusted: Option<f64>,
    /// Interval of the relative change (Hodges-Lehmann shift over the
    /// baseline median), same sign as `change`; None when the baseline
    /// median is 0 (a relative change of nothing has no meaning).
    pub change_ci: Option<(f64, f64)>,
    /// The relative change the test estimates (Hodges-Lehmann shift over
    /// the baseline median), same sign as `change`, always inside
    /// `change_ci`: the number the verdict gives. `change` (of the medians)
    /// can differ from it, and on skewed samples fall outside the interval.
    pub estimate: Option<f64>,
    /// Confidence level of `change_ci`.
    pub confidence: Option<f64>,
    /// Whether this test decided the verdict (primary and guardrails).
    pub in_verdict: bool,
}

/// Trials a comparison's statistics leave out.
#[derive(Debug, Clone, Copy, Default, Serialize, JsonSchema)]
pub struct LeftOut {
    pub warmup: u32,
    pub failed: u32,
}

/// The metric table of comparison `id`: the protocol's metrics first (even
/// when nothing reported them), then every other metric by name. `result`
/// is the stored verdict of a decided comparison.
pub fn metric_rows(
    store: &Store,
    e: &Experiment,
    id: &str,
    decided: bool,
    result: Option<&serde_json::Value>,
) -> Result<Vec<MetricRow>> {
    let p = &e.protocol;
    let mut stmt = store.conn().prepare(
        "SELECT metric, MAX(unit) FROM samples WHERE comparison = ?1 GROUP BY metric ORDER BY metric",
    )?;
    let reported: Vec<(String, Option<String>)> = stmt
        .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let unit_of = |m: &str| {
        reported
            .iter()
            .find(|(n, _)| n == m)
            .and_then(|(_, u)| u.clone())
    };
    let mut wanted: Vec<(String, Role, Option<Better>)> =
        vec![(p.metric.clone(), Role::Primary, Some(p.better))];
    for g in &p.guardrails {
        if !wanted.iter().any(|(m, ..)| *m == g.metric) {
            wanted.push((g.metric.clone(), Role::Guardrail, Some(g.better)));
        }
    }
    for (m, _) in &reported {
        if !wanted.iter().any(|(w, ..)| w == m) {
            wanted.push((m.clone(), Role::Secondary, None));
        }
    }
    let mut rows = Vec::new();
    for (metric, role, better) in wanted {
        let (base, cand) = experiment::samples(store, id, &metric)?;
        let med = |v: &[f64]| (!v.is_empty()).then(|| stats::median(v));
        let mad = |v: &[f64]| (!v.is_empty()).then(|| stats::mad(v));
        let (bm, cm) = (med(&base), med(&cand));
        let change = match (bm, cm) {
            (Some(b), Some(c)) if b != 0.0 => Some((c - b) / b.abs()),
            _ => None,
        };
        let difference = bm.zip(cm).map(|(b, c)| c - b);
        let relative = bm.is_some_and(|b| b != 0.0);
        let test = if decided && base.len() >= 2 && cand.len() >= 2 {
            match role {
                Role::Primary => stored_test(result.map(|r| &r["primary"]), better, relative),
                Role::Guardrail => stored_test(
                    result
                        .and_then(|r| r["guardrails"].as_array())
                        .and_then(|gs| gs.iter().find(|g| g["metric"] == metric.as_str())),
                    better,
                    relative,
                ),
                Role::Secondary => {
                    // Higher: the improvement interval is then the change's.
                    let m =
                        experiment::measure(&metric, Better::Higher, &base, &cand, p.alpha, None);
                    Some(MetricTest {
                        p: m.p,
                        p_adjusted: None,
                        change_ci: relative.then_some(m.improvement_ci),
                        estimate: relative.then_some(m.improvement),
                        confidence: relative.then_some(m.confidence),
                        in_verdict: false,
                    })
                }
            }
        } else {
            None
        };
        rows.push(MetricRow {
            unit: unit_of(&metric)
                .or_else(|| (role == Role::Primary).then(|| p.unit.clone()).flatten()),
            metric,
            role,
            better,
            n_baseline: base.len(),
            n_candidate: cand.len(),
            baseline_median: bm,
            candidate_median: cm,
            baseline_mad: mad(&base),
            candidate_mad: mad(&cand),
            change,
            difference,
            test,
        });
    }
    Ok(rows)
}

/// The test the verdict stored for a primary or guardrail metric, its
/// improvement interval (positive = better) turned into an interval of the
/// change (the sign of `change`). `relative`: the baseline median is not 0.
fn stored_test(
    m: Option<&serde_json::Value>,
    better: Option<Better>,
    relative: bool,
) -> Option<MetricTest> {
    let m = m.filter(|m| m.is_object())?;
    let p = m["p"].as_f64()?;
    let ci = m["improvement_ci"].as_array();
    let bounds = ci.and_then(|ci| Some((ci.first()?.as_f64()?, ci.get(1)?.as_f64()?)));
    let lower = better == Some(Better::Lower);
    let change_ci = bounds
        .filter(|_| relative)
        .map(|(lo, hi)| if lower { (-hi, -lo) } else { (lo, hi) });
    let estimate = m["improvement"]
        .as_f64()
        .filter(|_| relative)
        .map(|i| if lower { -i } else { i });
    Some(MetricTest {
        p,
        p_adjusted: m["p_adjusted"].as_f64(),
        change_ci,
        estimate,
        confidence: m["confidence"].as_f64().filter(|_| relative),
        in_verdict: true,
    })
}

/// Warmup and failed trials of comparison `id`, which the statistics leave
/// out (a failed warmup counts as a warmup).
pub fn left_out(store: &Store, id: &str) -> Result<LeftOut> {
    let (warmup, failed): (i64, i64) = store.conn().query_row(
        "SELECT COALESCE(SUM(warmup <> 0), 0), COALESCE(SUM(warmup = 0 AND state = 'failed'), 0)
           FROM trials WHERE comparison = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(LeftOut {
        warmup: warmup as u32,
        failed: failed as u32,
    })
}

/// One experiment in `exp list`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ListRow {
    pub experiment: String,
    pub best: String,
    pub hypothesis: String,
    pub protocol_hash: String,
    pub metric: String,
    /// The latest comparison, if any ran.
    pub latest: Option<Latest>,
    pub decisions: usize,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Latest {
    pub id: String,
    pub candidate: String,
    pub baseline: String,
    /// `running`, `decided`, `cancelled` or `failed`.
    pub status: String,
    pub verdict: Option<String>,
    pub baseline_trials: u32,
    pub candidate_trials: u32,
    /// Relative change of the primary metric's medians.
    pub change: Option<f64>,
    /// Candidate median minus baseline median: the change when the
    /// baseline's is 0 (#153).
    pub difference: Option<f64>,
    /// Scored trials that failed, which the trial counts include.
    pub failed_trials: u32,
    /// The primary metric's unit, as the workload reported it.
    pub unit: Option<String>,
}

/// Which experiments `exp list` shows (ADR 0040 §7).
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    /// A case-insensitive substring of the name.
    pub pattern: Option<String>,
    /// Only experiments with a running comparison.
    pub running: bool,
    /// Only experiments created within this long.
    pub since: Option<std::time::Duration>,
}

/// Every experiment with its latest comparison, newest first.
pub fn list(store: &Store) -> Result<Vec<ListRow>> {
    list_filtered(store, &ListFilter::default())
}

/// The experiments `filter` keeps, newest first.
pub fn list_filtered(store: &Store, filter: &ListFilter) -> Result<Vec<ListRow>> {
    let mut out = Vec::new();
    let pattern = filter.pattern.as_ref().map(|p| p.to_lowercase());
    let oldest = filter
        .since
        .map(|d| crate::ids::now_ms().saturating_sub(d.as_millis() as u64) as i64);
    for e in experiment::list(store)? {
        if pattern
            .as_ref()
            .is_some_and(|p| !e.name.to_lowercase().contains(p))
        {
            continue;
        }
        if let Some(oldest) = oldest {
            let created: i64 = store.conn().query_row(
                "SELECT created_ms FROM experiments WHERE name = ?1",
                params![e.name],
                |r| r.get(0),
            )?;
            if created < oldest {
                continue;
            }
        }
        let latest = match experiment::latest_comparison(store, &e.name)? {
            Some(id) => {
                let c = experiment::comparison_summary(store, &e, &id)?;
                let (base, cand) = experiment::samples(store, &id, &e.protocol.metric)?;
                let medians = (!base.is_empty() && !cand.is_empty())
                    .then(|| (stats::median(&base), stats::median(&cand)));
                let change = medians
                    .filter(|(b, _)| *b != 0.0)
                    .map(|(b, c)| (c - b) / b.abs());
                let difference = medians.map(|(b, c)| c - b);
                let unit: Option<String> = store.conn().query_row(
                    "SELECT MAX(unit) FROM samples WHERE comparison = ?1 AND metric = ?2",
                    params![id, e.protocol.metric],
                    |r| r.get(0),
                )?;
                let unit = unit.or_else(|| e.protocol.unit.clone());
                Some(Latest {
                    id,
                    candidate: c.candidate,
                    baseline: c.baseline,
                    status: c.status,
                    verdict: c.verdict,
                    baseline_trials: c.baseline_trials,
                    candidate_trials: c.candidate_trials,
                    change,
                    difference,
                    failed_trials: c.left_out.failed,
                    unit,
                })
            }
            None => None,
        };
        if filter.running && latest.as_ref().is_none_or(|l| l.status != "running") {
            continue;
        }
        let decisions: i64 = store.conn().query_row(
            "SELECT COUNT(*) FROM decisions WHERE experiment = ?1",
            params![e.name],
            |r| r.get(0),
        )?;
        out.push(ListRow {
            metric: e.protocol.metric.clone(),
            experiment: e.name,
            best: e.best,
            hypothesis: e.hypothesis,
            protocol_hash: e.protocol_hash,
            latest,
            decisions: decisions as usize,
        });
    }
    Ok(out)
}

/// A value in its unit, scaled for people: nanoseconds up to seconds, bytes
/// up to GB (decimal, as tools print transfer sizes), anything else with
/// about four significant digits (`short`).
pub fn human(v: f64, unit: Option<&str>) -> String {
    let unit = unit.unwrap_or("").trim();
    let time = match unit {
        "ns" => Some(1e-9),
        "us" | "µs" => Some(1e-6),
        "ms" => Some(1e-3),
        "s" => Some(1.0),
        _ => None,
    };
    if let Some(scale) = time {
        // 0 in the metric's own unit, not "0.000 ns" beside "4.500 ms".
        if v == 0.0 {
            return format!("0 {unit}");
        }
        let s = v * scale;
        let a = s.abs();
        return if a >= 1.0 {
            format!("{} s", fixed(s))
        } else if a >= 1e-3 {
            format!("{} ms", fixed(s * 1e3))
        } else if a >= 1e-6 {
            format!("{} µs", fixed(s * 1e6))
        } else {
            format!("{} ns", fixed(s * 1e9))
        };
    }
    if matches!(unit, "B" | "bytes" | "byte") {
        let a = v.abs();
        return if a >= 1e9 {
            format!("{:.2} GB", v / 1e9)
        } else if a >= 1e6 {
            format!("{:.2} MB", v / 1e6)
        } else if a >= 1e3 {
            format!("{:.2} KB", v / 1e3)
        } else {
            format!("{v:.0} B")
        };
    }
    let n = experiment::short(v);
    if unit.is_empty() {
        n
    } else {
        format!("{n} {unit}")
    }
}

/// Four significant digits, no exponent: 103.4, 9.712, 0.4812.
fn fixed(v: f64) -> String {
    let a = v.abs();
    if a >= 1000.0 {
        format!("{v:.0}")
    } else if a >= 100.0 {
        format!("{v:.1}")
    } else if a >= 10.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Better, human, stored_test};

    /// The verdict stores improvement (positive = better); the table shows
    /// the change (negative = lower). A lower-is-better metric that dropped
    /// 40% to 60% is an improvement of [+40%, +60%] and a change of
    /// [-60%, -40%] (review of #147).
    #[test]
    fn a_stored_improvement_becomes_a_change_of_the_right_sign() {
        let stored = serde_json::json!({
            "p": 0.01, "p_adjusted": 0.02, "confidence": 0.95, "improvement_ci": [0.4, 0.6]
        });
        let lower = stored_test(Some(&stored), Some(Better::Lower), true).unwrap();
        assert_eq!(lower.change_ci, Some((-0.6, -0.4)));
        assert_eq!(lower.p_adjusted, Some(0.02));
        let higher = stored_test(Some(&stored), Some(Better::Higher), true).unwrap();
        assert_eq!(higher.change_ci, Some((0.4, 0.6)));
        let zero = stored_test(Some(&stored), Some(Better::Lower), false).unwrap();
        assert_eq!(zero.change_ci, None, "no relative change of a zero median");
        assert_eq!(zero.p, 0.01);
    }

    #[test]
    fn values_are_scaled_to_their_unit() {
        // 0 in the metric's own unit (RC 0.3.8 candidate 4: "0.000 ns").
        assert_eq!(human(0.0, Some("ms")), "0 ms");
        assert_eq!(human(18_348_449.0, Some("ns")), "18.35 ms");
        assert_eq!(human(103_400.0, Some("ms")), "103.4 s");
        assert_eq!(human(540.0, Some("ns")), "540.0 ns");
        assert_eq!(human(2_500.0, Some("ns")), "2.500 µs");
        assert_eq!(human(14_800_000_000.0, Some("bytes")), "14.80 GB");
        assert_eq!(human(2_048.0, Some("B")), "2.05 KB");
        assert_eq!(human(12.0, Some("B")), "12 B");
        assert_eq!(human(0.93, Some("ratio")), "0.93 ratio");
        assert_eq!(human(100.0, None), "100");
    }
}
