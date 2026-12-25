//! Order statistics. Percentiles use the nearest-rank method on the sorted
//! samples, without interpolation: the value at rank ceil(q * n).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub n: usize,
    pub min: u64,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    pub max: u64,
    pub mean: u64,
}

pub fn percentile(sorted: &[u64], per_mille: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[(per_mille * sorted.len())
        .div_ceil(1000)
        .clamp(1, sorted.len())
        - 1]
}

pub fn summarize(samples: &[u64]) -> Summary {
    if samples.is_empty() {
        return Summary::default();
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    Summary {
        n: sorted.len(),
        min: sorted[0],
        p50: percentile(&sorted, 500),
        p95: percentile(&sorted, 950),
        p99: percentile(&sorted, 990),
        max: sorted[sorted.len() - 1],
        mean: (sorted.iter().map(|v| *v as u128).sum::<u128>() / sorted.len() as u128) as u64,
    }
}

/// Nanoseconds as milliseconds with about three significant digits.
pub fn ms(nanos: u64) -> String {
    let value = nanos as f64 / 1e6;
    if value >= 100.0 {
        format!("{value:.0}")
    } else if value >= 10.0 {
        format!("{value:.1}")
    } else if value >= 1.0 {
        format!("{value:.2}")
    } else {
        format!("{value:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_rank() {
        let v: Vec<u64> = (1..=100).collect();
        let s = summarize(&v);
        assert_eq!(
            (s.min, s.p50, s.p95, s.p99, s.max, s.mean),
            (1, 50, 95, 99, 100, 50)
        );
        assert_eq!(summarize(&[7]).p99, 7);
        assert_eq!(percentile(&[1, 2, 3], 990), 3);
        assert_eq!(percentile(&[], 500), 0);
        // 1,000 samples: p99 is the tenth largest.
        let v: Vec<u64> = (1..=1000).collect();
        assert_eq!(summarize(&v).p99, 990);
    }
}
