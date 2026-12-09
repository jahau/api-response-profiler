//! Summary statistics over measured samples.

use serde::{Deserialize, Serialize};

/// Wall-clock timing of the successful samples of one endpoint, in
/// milliseconds, rounded to microseconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimingStats {
    pub min: f64,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
    /// Median time until the response headers were received.
    pub ttfb_median: f64,
}

/// Response body sizes of the successful samples of one endpoint, in bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SizeStats {
    pub min: u64,
    pub median: u64,
    pub max: u64,
}

/// Median of the values; the mean of the two middle values for an even
/// count. `None` for no values.
pub fn median(values: &[f64]) -> Option<f64> {
    let sorted = sorted(values);
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(sorted[n / 2]),
        _ => Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2.0),
    }
}

/// Nearest-rank percentile: the smallest value such that at least `p`
/// percent of the values are less than or equal to it. With fewer than 20
/// samples the 95th percentile is the maximum.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    let sorted = sorted(values);
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

pub fn timing(total_ms: &[f64], ttfb_ms: &[f64]) -> Option<TimingStats> {
    let sorted_total = sorted(total_ms);
    Some(TimingStats {
        min: round_micros(*sorted_total.first()?),
        median: round_micros(median(total_ms)?),
        p95: round_micros(percentile(total_ms, 95.0)?),
        max: round_micros(*sorted_total.last()?),
        ttfb_median: round_micros(median(ttfb_ms)?),
    })
}

pub fn sizes(bytes: &[u64]) -> Option<SizeStats> {
    let mut sorted = bytes.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = match n {
        0 => return None,
        _ if n % 2 == 1 => sorted[n / 2],
        _ => (sorted[n / 2 - 1] + sorted[n / 2]) / 2,
    };
    Some(SizeStats {
        min: sorted[0],
        median,
        max: sorted[n - 1],
    })
}

fn sorted(values: &[f64]) -> Vec<f64> {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    sorted
}

pub fn round_micros(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_of_odd_and_even_counts() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0]), Some(3.0));
        assert_eq!(median(&[5.0, 1.0, 3.0]), Some(3.0));
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
    }

    #[test]
    fn nearest_rank_percentiles() {
        let values: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(percentile(&values, 95.0), Some(19.0));
        assert_eq!(percentile(&values, 50.0), Some(10.0));
        assert_eq!(percentile(&values, 100.0), Some(20.0));
        assert_eq!(percentile(&values, 0.0), Some(1.0));
        // With few samples p95 is the maximum.
        assert_eq!(percentile(&[1.0, 9.0, 2.0, 3.0, 4.0], 95.0), Some(9.0));
        assert_eq!(percentile(&[], 95.0), None);
    }

    #[test]
    fn timing_and_size_summaries() {
        let timing = timing(&[10.0004, 12.5, 11.0, 30.0], &[1.0, 2.0, 3.0, 4.0]).unwrap();
        assert_eq!(
            timing,
            TimingStats {
                min: 10.0,
                median: 11.75,
                p95: 30.0,
                max: 30.0,
                ttfb_median: 2.5
            }
        );
        assert_eq!(
            sizes(&[100, 300, 200, 201]),
            Some(SizeStats {
                min: 100,
                median: 200,
                max: 300
            })
        );
        assert_eq!(sizes(&[]), None);
    }
}
