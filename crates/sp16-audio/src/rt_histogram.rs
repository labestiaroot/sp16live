//! Zero-allocation fixed-size RT latency histogram (`INV-V3-13`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtLatencyPercentiles {
    pub count: u64,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
    pub p999_us: u32,
    pub max_us: u32,
    pub budget_pct_x100: u32,
    pub exceeds_5pct_budget: bool,
    pub exceeds_15pct_budget: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RtLatencyHistogram {
    pub buckets: [u64; 201],
    pub overflow: u64,
    pub count: u64,
    pub max_us: u32,
}

impl RtLatencyHistogram {
    pub fn new() -> Self {
        Self {
            buckets: [0u64; 201],
            overflow: 0,
            count: 0,
            max_us: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn record_us(&mut self, us: u32) {
        if us > self.max_us {
            self.max_us = us;
        }
        self.count = self.count.saturating_add(1);
        let idx = (us as usize) / 10usize;
        if idx >= 201usize {
            self.overflow = self.overflow.saturating_add(1);
        } else {
            self.buckets[idx] = self.buckets[idx].saturating_add(1);
        }
    }

    pub fn snapshot(&self, period_budget_us: u32) -> RtLatencyPercentiles {
        if self.count == 0 {
            return RtLatencyPercentiles {
                count: 0,
                p50_us: 0,
                p95_us: 0,
                p99_us: 0,
                p999_us: 0,
                max_us: self.max_us,
                budget_pct_x100: 0,
                exceeds_5pct_budget: false,
                exceeds_15pct_budget: false,
            };
        }

        let rank50 = self.count.div_ceil(2);
        let rank95 = (95u128 * u128::from(self.count)).div_ceil(100u128) as u64;
        let rank99 = (99u128 * u128::from(self.count)).div_ceil(100u128) as u64;
        let rank999 = (999u128 * u128::from(self.count)).div_ceil(1000u128) as u64;
        let targets = [rank50, rank95, rank99, rank999];
        let mut results = [0u32; 4];
        let mut ti = 0usize;
        let mut cum: u64 = 0;
        for (idx, &bucket_count) in self.buckets.iter().enumerate() {
            cum = cum.saturating_add(bucket_count);
            while ti < 4 && cum >= targets[ti] {
                results[ti] = (idx * 10) as u32;
                ti += 1;
            }
            if ti >= 4 {
                break;
            }
        }
        if ti < 4 {
            cum = cum.saturating_add(self.overflow);
            while ti < 4 && cum >= targets[ti] {
                results[ti] = self.max_us;
                ti += 1;
            }
        }

        let mut exceed: u64 = 0;
        for (idx, &bucket_count) in self.buckets.iter().enumerate() {
            if (idx * 10 + 9) as u32 > period_budget_us {
                exceed = exceed.saturating_add(bucket_count);
            }
        }
        if period_budget_us < 2010 {
            exceed = exceed.saturating_add(self.overflow);
        }
        let budget_pct_x100 = if self.count == 0 {
            0u32
        } else {
            ((exceed as u128 * 10000u128) / (self.count as u128)) as u32
        };

        RtLatencyPercentiles {
            count: self.count,
            p50_us: results[0],
            p95_us: results[1],
            p99_us: results[2],
            p999_us: results[3],
            max_us: self.max_us,
            budget_pct_x100,
            exceeds_5pct_budget: budget_pct_x100 > 500,
            exceeds_15pct_budget: budget_pct_x100 > 1500,
        }
    }
}

impl Default for RtLatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_audit;

    #[test]
    fn exact_percentiles_basic() {
        let mut h = RtLatencyHistogram::new();
        for us in [10u32, 20, 30, 40, 50, 60, 70, 80, 90, 100] {
            h.record_us(us);
        }
        let s = h.snapshot(1451);
        assert_eq!(s.count, 10);
        assert_eq!(s.p50_us, 50);
        assert_eq!(s.p95_us, 100);
        assert_eq!(s.p99_us, 100);
        assert_eq!(s.p999_us, 100);
        assert_eq!(s.max_us, 100);
        assert_eq!(s.budget_pct_x100, 0);
        assert!(!s.exceeds_5pct_budget);
        assert!(!s.exceeds_15pct_budget);
    }

    #[test]
    fn overflow_and_budget() {
        let mut h = RtLatencyHistogram::new();
        for _ in 0..95 {
            h.record_us(100);
        }
        for _ in 0..5 {
            h.record_us(2000);
        }
        let s = h.snapshot(1451);
        assert_eq!(s.count, 100);
        assert_eq!(s.max_us, 2000);
        assert_eq!(s.budget_pct_x100, 500);
        assert!(!s.exceeds_5pct_budget);
        assert!(!s.exceeds_15pct_budget);
    }

    #[test]
    fn budget_bucket_upper_edge_and_overflow_threshold() {
        // H3-04: bucket 1450..1459 (upper edge 1459) exceeds a 1451 us
        // budget, bucket 2001..=2009 (upper edge 2009) exceeds 1451 but
        // not 2009, and the overflow bucket (>= 2010) exceeds budgets
        // below 2010 only.
        let mut h = RtLatencyHistogram::new();
        for _ in 0..97 {
            h.record_us(100);
        }
        h.record_us(1455);
        h.record_us(2005);
        h.record_us(2500);
        assert_eq!(h.snapshot(1451).budget_pct_x100, 300);
        assert_eq!(h.snapshot(2009).budget_pct_x100, 100);
        assert_eq!(h.snapshot(2010).budget_pct_x100, 0);
    }

    #[test]
    fn zero_heap_allocations() {
        rt_audit::reset_rt_alloc_count();
        rt_audit::enter_rt_scope();
        let mut h = RtLatencyHistogram::new();
        for i in 0..1000u32 {
            h.record_us(i % 2005);
        }
        let _ = h.snapshot(1451);
        h.reset();
        rt_audit::exit_rt_scope();
        assert_eq!(rt_audit::rt_alloc_count(), 0);
    }
}
