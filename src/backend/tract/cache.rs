//! Concretized recognizer plan cache.

use super::*;

/// Cache key for concretized recognizer plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PlanKey {
    pub(crate) vertical: bool,
    pub(crate) batch: usize,
    pub(crate) frames: usize,
}

/// Bounded LRU cache for concretized recognizer plans.
///
/// Recency decides eviction so a long-running process serving many distinct
/// `(batch, frames)` shapes cannot grow memory without limit, while shapes that
/// keep being used survive one-off scans. A pure cyclic scan over more keys than
/// the capacity still misses every revisit; the capacity has to cover the
/// working set for that pattern (see `docs/adr/0002-plan-cache-capacity.md`).
pub(crate) struct BoundedCache<K: Eq + Hash + Copy, V> {
    map: HashMap<K, V>,
    /// Front is the least recently used key, back the most recently used.
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + Hash + Copy, V> BoundedCache<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Moves `key` to the most-recently-used end. Linear over at most
    /// `capacity` entries (32 in production), so no second index is needed.
    pub(crate) fn touch(&mut self, key: &K) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
            self.order.push_back(*key);
        }
    }

    /// Membership check that leaves recency untouched.
    pub(crate) fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            self.touch(key);
            self.map.get(key)
        } else {
            None
        }
    }

    /// Inserts only when `key` is absent.
    ///
    /// An existing key keeps its value and only has its recency refreshed; this
    /// is defensive because `concretized_plan` inserts after a miss. Callers
    /// must not rely on this method to overwrite a cached plan.
    pub(crate) fn insert_if_absent(&mut self, key: K, value: V) {
        if self.map.contains_key(&key) {
            self.touch(&key);
            return;
        }
        while self.map.len() >= self.capacity {
            match self.order.pop_front() {
                Some(least_recent) => {
                    self.map.remove(&least_recent);
                }
                None => break,
            }
        }
        self.order.push_back(key);
        self.map.insert(key, value);
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

/// Number of new plans that can be inserted without evicting cached entries.
pub(crate) fn prebuild_slots(cached: usize, capacity: usize) -> usize {
    capacity.saturating_sub(cached)
}

/// Minimum number of missing plans worth building ahead of inference.
///
/// A single plan would be optimized on a worker thread only to be awaited
/// immediately, so prebuilding starts at two plans.
pub(crate) const MIN_PREBUILD_PLANS: usize = 2;

/// Selects the plan keys to prebuild for `batches`.
///
/// Requests that fail [`validate_recognizer_input`] are skipped here; the
/// serial path reports their errors. Keeps the first occurrence of every
/// distinct key that `contains` reports as not cached, truncates to the cache's
/// remaining capacity (so prebuilding never evicts a plan this call still
/// needs), and returns nothing below [`MIN_PREBUILD_PLANS`] keys.
pub(crate) fn select_prebuild_keys(
    batches: &[RecognizerBatch],
    cached_len: usize,
    capacity: usize,
    contains: impl Fn(&PlanKey) -> bool,
) -> Vec<PlanKey> {
    let mut missing: Vec<PlanKey> = Vec::new();
    for request in batches {
        if validate_recognizer_input(request.batch, request.frames, request.input.len()).is_err() {
            continue;
        }
        let key = PlanKey {
            vertical: request.orientation == Orientation::Vertical,
            batch: request.batch,
            frames: request.frames,
        };
        if !contains(&key) && !missing.contains(&key) {
            missing.push(key);
        }
    }
    missing.truncate(prebuild_slots(cached_len, capacity));
    if missing.len() < MIN_PREBUILD_PLANS {
        return Vec::new();
    }
    missing
}
/// Builds the plan cache only when concretized plans are enabled, so the
/// default symbolic path never takes a lock.
pub(crate) fn plan_cache_for(capacity: usize) -> Option<Mutex<BoundedCache<PlanKey, SharedPlan>>> {
    if capacity == 0 {
        None
    } else {
        Some(Mutex::new(BoundedCache::new(capacity)))
    }
}
