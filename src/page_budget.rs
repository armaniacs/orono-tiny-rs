//! Engine-wide page-memory reservation.
//!
//! `recognize_pages` can hold several page images at once. The per-page budgets
//! in [`crate::recognize`] bound the work inside one page, but nothing bounds
//! their sum, so two large pages can double the transient footprint. This
//! module adds a shared counter with a condition variable: a page reserves its
//! estimated bytes before preparing the RGB8 image and releases them through an
//! RAII guard on success, error and panic.

use std::sync::{Condvar, Mutex, MutexGuard};

/// Fixed per-page working set beyond the RGB8 buffer.
///
/// Covers the detector's 1024x1024 input (3 planes of `f32`), the valid mask,
/// the `text_logits` output (2 planes of `f32`), PSE/contour maps and `tract`'s
/// transient detector activations, rounded up conservatively.
const DETECTOR_WORKING_SET_BYTES: usize = 64 * 1024 * 1024;

/// Estimated transient bytes for processing one page of `width` x `height`.
///
/// The RGB8 copy (3 B/pixel) dominates large pages; the detector working set
/// and the recognizer's retained budget are per-page upper bounds added on top
/// (see [`crate::recognize::RECOGNIZER_RETAINED_BUDGET_BYTES`]). Zero-sized
/// pages reserve nothing because the pipeline returns before any allocation.
/// The estimate only feeds the cross-page reservation, never batching or
/// outputs, and saturating arithmetic keeps extreme dimensions from
/// overflowing.
pub(crate) fn estimated_page_bytes(width: u32, height: u32) -> usize {
    if width == 0 || height == 0 {
        return 0;
    }
    (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(3)
        .saturating_add(DETECTOR_WORKING_SET_BYTES)
        .saturating_add(crate::recognize::RECOGNIZER_RETAINED_BUDGET_BYTES)
}

/// One page's reservation; the bytes return to the budget on drop.
pub(crate) struct PageReservation<'a> {
    budget: &'a PageBudget,
    reserved: usize,
}

impl Drop for PageReservation<'_> {
    fn drop(&mut self) {
        if self.reserved > 0 {
            self.budget.release(self.reserved);
        }
    }
}

/// Shared page-memory budget for one engine.
///
/// `capacity = None` keeps the unbounded (pre-budget) behavior: reserving is
/// free. A bounded budget never lets the reserved sum exceed its capacity;
/// a page larger than the whole capacity reserves the capacity itself so it
/// runs alone instead of waiting forever.
pub(crate) struct PageBudget {
    capacity: Option<usize>,
    state: Mutex<BudgetState>,
    released: Condvar,
}

#[derive(Debug, Default)]
struct BudgetState {
    reserved: usize,
    /// Oversized requests waiting for the whole budget.
    waiting_solo: usize,
}

impl PageBudget {
    /// Creates a budget of `capacity` bytes, or an unbounded one for `None`.
    pub(crate) fn new(capacity: Option<usize>) -> Self {
        Self {
            capacity,
            state: Mutex::new(BudgetState::default()),
            released: Condvar::new(),
        }
    }

    /// Reserves `bytes`, waiting until they fit.
    ///
    /// A request larger than the whole budget reserves the whole budget, so it
    /// runs alone rather than waiting forever. A waiting oversized request
    /// blocks new normal reservations so a stream of small pages cannot starve
    /// it. The returned guard releases the reservation on every exit path.
    pub(crate) fn reserve(&self, bytes: usize) -> PageReservation<'_> {
        let Some(capacity) = self.capacity else {
            return PageReservation {
                budget: self,
                reserved: 0,
            };
        };
        if bytes == 0 {
            return PageReservation {
                budget: self,
                reserved: 0,
            };
        }
        let mut state = self.lock();
        let solo = bytes > capacity;
        if solo {
            state.waiting_solo += 1;
        }
        while !can_start(&state, bytes.min(capacity), capacity, solo) {
            state = self
                .released
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if solo {
            state.waiting_solo -= 1;
        }
        let reserved = bytes.min(capacity);
        state.reserved += reserved;
        PageReservation {
            budget: self,
            reserved,
        }
    }

    fn release(&self, reserved: usize) {
        let mut state = self.lock();
        debug_assert!(state.reserved >= reserved);
        state.reserved = state.reserved.saturating_sub(reserved);
        drop(state);
        self.released.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, BudgetState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    fn reserved(&self) -> usize {
        self.lock().reserved
    }
}

/// Whether a request may reserve now.
///
/// `wanted` is already clamped to the capacity. Normal requests yield to a
/// waiting oversized request; the oversized request itself needs the whole
/// budget to be free.
fn can_start(state: &BudgetState, wanted: usize, capacity: usize, solo: bool) -> bool {
    if !solo && state.waiting_solo > 0 {
        return false;
    }
    state
        .reserved
        .checked_add(wanted)
        .is_some_and(|total| total <= capacity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn estimated_page_bytes_grows_with_pixels_and_saturates() {
        assert_eq!(estimated_page_bytes(0, 100), 0);
        assert_eq!(estimated_page_bytes(100, 0), 0);
        let small = estimated_page_bytes(64, 64);
        let large = estimated_page_bytes(1024, 1024);
        assert!(large > small);
        assert_eq!(
            large - small,
            (1024 * 1024 - 64 * 64) * 3,
            "only the RGB term depends on the pixel count"
        );
        assert_eq!(estimated_page_bytes(u32::MAX, u32::MAX), usize::MAX);
    }

    #[test]
    fn unbounded_budget_never_blocks_or_accounts() {
        let budget = PageBudget::new(None);
        let first = budget.reserve(usize::MAX);
        let second = budget.reserve(usize::MAX);
        assert_eq!(budget.reserved(), 0);
        drop((first, second));
        assert_eq!(budget.reserved(), 0);
    }

    #[test]
    fn zero_byte_request_is_admitted_immediately() {
        let budget = PageBudget::new(Some(4));
        let held = budget.reserve(4);
        let zero = budget.reserve(0);
        assert_eq!(budget.reserved(), 4);
        drop(zero);
        drop(held);
        assert_eq!(budget.reserved(), 0);
    }

    #[test]
    fn can_start_enforces_capacity_and_solo_priority() {
        let state = |reserved, waiting_solo| BudgetState {
            reserved,
            waiting_solo,
        };
        assert!(can_start(&state(0, 0), 10, 10, false));
        assert!(!can_start(&state(1, 0), 10, 10, false));
        assert!(can_start(&state(0, 0), 10, 10, true));
        assert!(!can_start(&state(1, 0), 10, 10, true));
        // A waiting oversized request blocks normal reservations that would fit.
        assert!(!can_start(&state(0, 1), 1, 10, false));
        // The oversized request itself is not blocked by its own marker.
        assert!(can_start(&state(0, 1), 10, 10, true));
        // An addition that would overflow is treated as not fitting.
        assert!(!can_start(&state(usize::MAX, 0), 1, usize::MAX, false));
    }

    #[test]
    fn exact_fit_waits_for_release_and_wakes_up() {
        let budget = PageBudget::new(Some(10));
        std::thread::scope(|scope| {
            let first = budget.reserve(10);
            let (started_tx, started_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let shared = &budget;
            scope.spawn(move || {
                started_tx.send(()).unwrap();
                let second = shared.reserve(10);
                done_tx.send(second.reserved).unwrap();
            });
            started_rx.recv().unwrap();
            assert!(
                done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                "second reservation must wait while the first is held"
            );
            drop(first);
            assert_eq!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap(), 10);
        });
        assert_eq!(budget.reserved(), 0);
    }

    #[test]
    fn oversized_request_takes_the_whole_budget_and_serializes() {
        let budget = PageBudget::new(Some(10));
        std::thread::scope(|scope| {
            let oversized = budget.reserve(25);
            assert_eq!(budget.reserved(), 10, "an oversized page reserves all");
            let (done_tx, done_rx) = mpsc::channel();
            let shared = &budget;
            scope.spawn(move || {
                let second = shared.reserve(25);
                done_tx.send(second.reserved).unwrap();
            });
            assert!(
                done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                "a second oversized page must wait for the first"
            );
            drop(oversized);
            assert_eq!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap(), 10);
        });
        assert_eq!(budget.reserved(), 0);
    }

    #[test]
    fn reservation_is_released_when_dropped_during_unwind() {
        let budget = PageBudget::new(Some(10));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = budget.reserve(10);
            panic!("page processing panic");
        }));
        assert!(panicked.is_err());
        assert_eq!(budget.reserved(), 0);
        // The budget is usable again after the unwind.
        let _next = budget.reserve(10);
    }

    #[test]
    fn concurrent_reservations_never_exceed_capacity_or_leak() {
        const CAPACITY: usize = 64;
        let budget = PageBudget::new(Some(CAPACITY));
        let shared = &budget;
        std::thread::scope(|scope| {
            for worker in 0..8usize {
                scope.spawn(move || {
                    for step in 0..200usize {
                        let bytes = (worker + step) % 29 + 1;
                        let guard = shared.reserve(bytes);
                        assert!(shared.reserved() <= CAPACITY);
                        if step % 7 == 0 {
                            std::thread::yield_now();
                        }
                        drop(guard);
                    }
                });
            }
        });
        assert_eq!(budget.reserved(), 0);
    }
}
