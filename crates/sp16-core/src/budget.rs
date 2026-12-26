use core::sync::atomic::{AtomicUsize, Ordering};

pub const MIB: usize = 1024 * 1024;
pub const TOTAL_DDR3_BYTES: usize = 1024 * MIB;
pub const APP_MAX_BYTES: usize = 832 * MIB;

pub const SAMPLE_POOL_MAX_BYTES: usize = 448 * MIB;
pub const CLAP_POOL_MAX_BYTES: usize = 128 * MIB;
pub const UNDO_POOL_MAX_BYTES: usize = 64 * MIB;
pub const FX_POOL_MAX_BYTES: usize = 64 * MIB;
pub const IMPORT_POOL_MAX_BYTES: usize = 64 * MIB;
pub const UI_POOL_MAX_BYTES: usize = 32 * MIB;
pub const CORE_POOL_MAX_BYTES: usize = 32 * MIB;

const _: () = {
    let sum = SAMPLE_POOL_MAX_BYTES
        + CLAP_POOL_MAX_BYTES
        + UNDO_POOL_MAX_BYTES
        + FX_POOL_MAX_BYTES
        + IMPORT_POOL_MAX_BYTES
        + UI_POOL_MAX_BYTES
        + CORE_POOL_MAX_BYTES;
    assert!(sum == APP_MAX_BYTES, "Pool ceilings must sum to 832 MiB");
    assert!(
        APP_MAX_BYTES < TOTAL_DDR3_BYTES,
        "App budget must leave OS headroom inside 1024 MiB DDR3"
    );
};

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum BudgetPool {
    SamplePool = 0,
    Clap = 1,
    Undo = 2,
    Fx = 3,
    Import = 4,
    Ui = 5,
    Core = 6,
}

impl BudgetPool {
    pub const COUNT: usize = 7;

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn ceiling_bytes(self) -> usize {
        match self {
            Self::SamplePool => SAMPLE_POOL_MAX_BYTES,
            Self::Clap => CLAP_POOL_MAX_BYTES,
            Self::Undo => UNDO_POOL_MAX_BYTES,
            Self::Fx => FX_POOL_MAX_BYTES,
            Self::Import => IMPORT_POOL_MAX_BYTES,
            Self::Ui => UI_POOL_MAX_BYTES,
            Self::Core => CORE_POOL_MAX_BYTES,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum BudgetError {
    PoolCeilingExceeded {
        pool: BudgetPool,
        requested: usize,
        available: usize,
    },
    GlobalCeilingExceeded {
        requested: usize,
        available: usize,
    },
    ArithmeticOverflow,
}

#[derive(Debug)]
pub struct MemoryBudget {
    pool_used: [AtomicUsize; BudgetPool::COUNT],
    total_used: AtomicUsize,
}

impl MemoryBudget {
    #[inline]
    pub const fn new() -> Self {
        Self {
            pool_used: [
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
            ],
            total_used: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn used(&self, pool: BudgetPool) -> usize {
        self.pool_used[pool.index()].load(Ordering::Acquire)
    }

    #[inline]
    pub fn total_used(&self) -> usize {
        self.total_used.load(Ordering::Acquire)
    }

    #[inline]
    pub fn remaining(&self, pool: BudgetPool) -> usize {
        pool.ceiling_bytes().saturating_sub(self.used(pool))
    }

    pub fn try_reserve(
        &self,
        pool: BudgetPool,
        bytes: usize,
    ) -> Result<BudgetGuard<'_>, BudgetError> {
        let ceiling = pool.ceiling_bytes();
        let slot = &self.pool_used[pool.index()];

        let mut cur_pool = slot.load(Ordering::Acquire);
        loop {
            let Some(next_pool) = cur_pool.checked_add(bytes) else {
                return Err(BudgetError::ArithmeticOverflow);
            };
            if next_pool > ceiling {
                return Err(BudgetError::PoolCeilingExceeded {
                    pool,
                    requested: bytes,
                    available: ceiling.saturating_sub(cur_pool),
                });
            }
            match slot.compare_exchange_weak(
                cur_pool,
                next_pool,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => cur_pool = observed,
            }
        }

        let mut cur_total = self.total_used.load(Ordering::Acquire);
        loop {
            let Some(next_total) = cur_total.checked_add(bytes) else {
                slot.fetch_sub(bytes, Ordering::AcqRel);
                return Err(BudgetError::ArithmeticOverflow);
            };
            if next_total > APP_MAX_BYTES {
                slot.fetch_sub(bytes, Ordering::AcqRel);
                return Err(BudgetError::GlobalCeilingExceeded {
                    requested: bytes,
                    available: APP_MAX_BYTES.saturating_sub(cur_total),
                });
            }
            match self.total_used.compare_exchange_weak(
                cur_total,
                next_total,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => cur_total = observed,
            }
        }

        Ok(BudgetGuard {
            budget: self,
            pool,
            bytes,
        })
    }

    fn release(&self, pool: BudgetPool, bytes: usize) {
        self.pool_used[pool.index()].fetch_sub(bytes, Ordering::AcqRel);
        self.total_used.fetch_sub(bytes, Ordering::AcqRel);
    }
}

impl Default for MemoryBudget {
    fn default() -> Self {
        Self::new()
    }
}

#[must_use]
#[derive(Debug)]
pub struct BudgetGuard<'a> {
    budget: &'a MemoryBudget,
    pool: BudgetPool,
    bytes: usize,
}

impl BudgetGuard<'_> {
    #[inline]
    pub const fn pool(&self) -> BudgetPool {
        self.pool
    }

    #[inline]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for BudgetGuard<'_> {
    fn drop(&mut self) {
        self.budget.release(self.pool, self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_reserves_enforces_ceilings_and_releases_on_drop() {
        let budget = MemoryBudget::new();
        {
            let guard = budget.try_reserve(BudgetPool::Ui, 16 * MIB);
            assert!(guard.is_ok());
            assert_eq!(budget.used(BudgetPool::Ui), 16 * MIB);
            assert_eq!(budget.total_used(), 16 * MIB);

            let over = budget.try_reserve(BudgetPool::Ui, 17 * MIB);
            assert_eq!(
                over.err(),
                Some(BudgetError::PoolCeilingExceeded {
                    pool: BudgetPool::Ui,
                    requested: 17 * MIB,
                    available: 16 * MIB,
                })
            );
            assert_eq!(budget.used(BudgetPool::Ui), 16 * MIB);
        }

        assert_eq!(budget.used(BudgetPool::Ui), 0);
        assert_eq!(budget.total_used(), 0);
    }

    #[test]
    fn budget_overflow_is_rejected_without_corrupting_counters() {
        let budget = MemoryBudget::new();
        let res = budget.try_reserve(BudgetPool::Core, usize::MAX);
        assert!(res.is_err());
        assert_eq!(budget.total_used(), 0);
    }
}
