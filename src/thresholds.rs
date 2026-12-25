//! Regression thresholds and the arithmetic that applies them.

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

/// Effective thresholds for one endpoint.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Thresholds {
    /// Maximum allowed increase of the median response size, in percent.
    pub size_increase_percent: Option<f64>,
    /// Maximum allowed decrease of the median response size, in percent.
    pub size_decrease_percent: Option<f64>,
    /// Size changes of at most this many bytes never count as regressions.
    pub size_min_delta_bytes: u64,
    /// Maximum allowed increase of the median response time, in percent.
    pub timing_median_increase_percent: Option<f64>,
    /// Maximum allowed increase of the 95th percentile response time, in percent.
    pub timing_p95_increase_percent: Option<f64>,
    /// Timing increases of at most this many milliseconds never count as
    /// regressions, whatever the percentage.
    pub timing_min_delta_ms: f64,
    pub fail_on_status_change: bool,
    pub fail_on_removed_fields: bool,
    pub fail_on_type_changes: bool,
    pub fail_on_added_fields: bool,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            size_increase_percent: Some(10.0),
            size_decrease_percent: None,
            size_min_delta_bytes: 0,
            timing_median_increase_percent: Some(50.0),
            timing_p95_increase_percent: None,
            timing_min_delta_ms: 10.0,
            fail_on_status_change: true,
            fail_on_removed_fields: true,
            fail_on_type_changes: true,
            fail_on_added_fields: false,
        }
    }
}

/// Thresholds as written in a config file: every field is optional and
/// overrides the inherited value.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdOverrides {
    pub size_increase_percent: Option<Limit>,
    pub size_decrease_percent: Option<Limit>,
    pub size_min_delta_bytes: Option<u64>,
    pub timing_median_increase_percent: Option<Limit>,
    pub timing_p95_increase_percent: Option<Limit>,
    pub timing_min_delta_ms: Option<f64>,
    pub fail_on_status_change: Option<bool>,
    pub fail_on_removed_fields: Option<bool>,
    pub fail_on_type_changes: Option<bool>,
    pub fail_on_added_fields: Option<bool>,
}

/// A percentage limit, or `"off"` to disable the check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit(pub Option<f64>);

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            Text(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Number(n) if n.is_finite() && n >= 0.0 => Ok(Limit(Some(n))),
            Raw::Number(_) => Err(de::Error::custom(
                "a percentage limit must be a finite number of at least 0",
            )),
            Raw::Text(text) if text.eq_ignore_ascii_case("off") => Ok(Limit(None)),
            Raw::Text(_) => Err(de::Error::custom(
                "a percentage limit must be a number or \"off\"",
            )),
        }
    }
}

impl ThresholdOverrides {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(ms) = self.timing_min_delta_ms
            && !(ms.is_finite() && ms >= 0.0)
        {
            return Err("timing_min_delta_ms must be a finite number of at least 0".into());
        }
        Ok(())
    }
}

impl Thresholds {
    pub fn apply(&mut self, overrides: &ThresholdOverrides) {
        if let Some(Limit(v)) = overrides.size_increase_percent {
            self.size_increase_percent = v;
        }
        if let Some(Limit(v)) = overrides.size_decrease_percent {
            self.size_decrease_percent = v;
        }
        if let Some(v) = overrides.size_min_delta_bytes {
            self.size_min_delta_bytes = v;
        }
        if let Some(Limit(v)) = overrides.timing_median_increase_percent {
            self.timing_median_increase_percent = v;
        }
        if let Some(Limit(v)) = overrides.timing_p95_increase_percent {
            self.timing_p95_increase_percent = v;
        }
        if let Some(v) = overrides.timing_min_delta_ms {
            self.timing_min_delta_ms = v;
        }
        if let Some(v) = overrides.fail_on_status_change {
            self.fail_on_status_change = v;
        }
        if let Some(v) = overrides.fail_on_removed_fields {
            self.fail_on_removed_fields = v;
        }
        if let Some(v) = overrides.fail_on_type_changes {
            self.fail_on_type_changes = v;
        }
        if let Some(v) = overrides.fail_on_added_fields {
            self.fail_on_added_fields = v;
        }
    }
}

/// Relative change from `baseline` to `candidate` in percent; `None` when
/// the baseline is zero.
pub fn percent_change(baseline: f64, candidate: f64) -> Option<f64> {
    (baseline != 0.0).then_some((candidate - baseline) / baseline * 100.0)
}

/// Whether `candidate` exceeds `baseline` by more than `limit_percent`
/// percent and by more than `min_delta` in absolute terms. Both conditions
/// must hold; a change exactly at a limit is not a regression. A zero
/// baseline regresses on any increase larger than `min_delta`.
pub fn increase_exceeds(
    baseline: f64,
    candidate: f64,
    limit_percent: Option<f64>,
    min_delta: f64,
) -> bool {
    let Some(limit) = limit_percent else {
        return false;
    };
    let delta = candidate - baseline;
    if delta <= min_delta {
        return false;
    }
    if baseline <= 0.0 {
        return true;
    }
    // delta / baseline * 100 > limit, without the rounding of a division.
    delta * 100.0 > limit * baseline
}

/// Whether `candidate` is below `baseline` by more than `limit_percent`
/// percent of the baseline and by more than `min_delta`.
pub fn decrease_exceeds(
    baseline: f64,
    candidate: f64,
    limit_percent: Option<f64>,
    min_delta: f64,
) -> bool {
    let Some(limit) = limit_percent else {
        return false;
    };
    let delta = baseline - candidate;
    delta > min_delta && baseline > 0.0 && delta * 100.0 > limit * baseline
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn increase_must_exceed_both_percentage_and_absolute_delta() {
        // Exactly at the limit is not a regression.
        assert!(!increase_exceeds(100.0, 110.0, Some(10.0), 0.0));
        assert!(increase_exceeds(100.0, 110.001, Some(10.0), 0.0));
        // Large percentage, but within the absolute noise floor.
        assert!(!increase_exceeds(1.0, 9.0, Some(50.0), 10.0));
        assert!(increase_exceeds(1.0, 11.5, Some(50.0), 10.0));
        // Large absolute delta, but within the percentage.
        assert!(!increase_exceeds(1000.0, 1400.0, Some(50.0), 10.0));
        // Decreases never count as increases.
        assert!(!increase_exceeds(100.0, 10.0, Some(0.0), 0.0));
        // Disabled.
        assert!(!increase_exceeds(1.0, 1000.0, None, 0.0));
    }

    #[test]
    fn zero_baseline_regresses_on_any_increase_above_min_delta() {
        assert!(increase_exceeds(0.0, 1.0, Some(1000.0), 0.0));
        assert!(!increase_exceeds(0.0, 0.0, Some(0.0), 0.0));
        assert!(!increase_exceeds(0.0, 64.0, Some(10.0), 64.0));
        assert_eq!(percent_change(0.0, 5.0), None);
        assert_eq!(percent_change(200.0, 250.0), Some(25.0));
    }

    #[test]
    fn decreases() {
        assert!(decrease_exceeds(100.0, 49.0, Some(50.0), 0.0));
        assert!(!decrease_exceeds(100.0, 50.0, Some(50.0), 0.0));
        assert!(!decrease_exceeds(100.0, 10.0, Some(50.0), 100.0));
        assert!(!decrease_exceeds(100.0, 10.0, None, 0.0));
        assert!(!decrease_exceeds(0.0, 0.0, Some(0.0), 0.0));
    }

    #[test]
    fn overrides_apply_and_off_disables() {
        let overrides: ThresholdOverrides = toml::from_str(
            "size_increase_percent = \"off\"\ntiming_median_increase_percent = 20\ntiming_p95_increase_percent = 75.5\nfail_on_added_fields = true\n",
        )
        .unwrap();
        let mut thresholds = Thresholds::default();
        thresholds.apply(&overrides);
        assert_eq!(thresholds.size_increase_percent, None);
        assert_eq!(thresholds.timing_median_increase_percent, Some(20.0));
        assert_eq!(thresholds.timing_p95_increase_percent, Some(75.5));
        assert!(thresholds.fail_on_added_fields);
        assert!(thresholds.fail_on_removed_fields);
    }

    #[test]
    fn invalid_limits_are_rejected() {
        for text in [
            "size_increase_percent = -1",
            "size_increase_percent = \"lots\"",
            "size_increase_percent = nan",
            "unknown_threshold = 1",
        ] {
            assert!(
                toml::from_str::<ThresholdOverrides>(text).is_err(),
                "{text}"
            );
        }
        let overrides: ThresholdOverrides = toml::from_str("timing_min_delta_ms = -5.0").unwrap();
        assert!(overrides.validate().is_err());
    }
}
