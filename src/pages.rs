//! Concurrent page processing (`recognize_pages` / `recognize_pages_with`).
//!
//! Each worker pulls at most one page from the shared iterator and waits for
//! the sink to accept its previous result before pulling the next one, so a
//! `ControlFlow::Break` cannot race with a new page starting and in-flight
//! pages finish before the call returns.

use std::borrow::Borrow;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;

use image::DynamicImage;

use crate::error::OronoError;
use crate::types::TextLine;
use crate::OronoOcr;

/// Shared page supply. The stop flag is separate from the iterator lock so a
/// `Break` never waits for a slow user iterator, while the index still advances
/// under the same lock as the pull.
struct PageSource<I> {
    state: Mutex<SourceState<I>>,
    stopped: AtomicBool,
}

struct SourceState<I> {
    iter: I,
    next_index: usize,
}

/// Result of polling the shared page supply.
enum PagePull<T> {
    Page(usize, T),
    Stopped,
    Panic(usize, Box<dyn std::any::Any + Send>),
}

impl<I: Iterator> PageSource<I> {
    fn new(iter: I) -> Self {
        Self {
            state: Mutex::new(SourceState {
                iter,
                next_index: 0,
            }),
            stopped: AtomicBool::new(false),
        }
    }

    fn next_page(source: &Self) -> PagePull<I::Item> {
        if source.stopped.load(Ordering::SeqCst) {
            return PagePull::Stopped;
        }
        let mut state = source
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index = state.next_index;
        // AssertUnwindSafe: a panicking iterator stops the supply, and the
        // iterator is never polled again after the panic.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.iter.next())) {
            Ok(Some(item)) => {
                state.next_index += 1;
                drop(state);
                // A `Break` may have raced with this pull: discard the page
                // instead of starting it.
                if source.stopped.load(Ordering::SeqCst) {
                    PagePull::Stopped
                } else {
                    PagePull::Page(index, item)
                }
            }
            Ok(None) => {
                source.stopped.store(true, Ordering::SeqCst);
                PagePull::Stopped
            }
            Err(payload) => {
                source.stopped.store(true, Ordering::SeqCst);
                PagePull::Panic(index, payload)
            }
        }
    }

    fn stop(source: &Self) {
        source.stopped.store(true, Ordering::SeqCst);
    }
}

/// Default number of pages kept in flight by [`OronoOcr::recognize_pages`].
///
/// The detector's pool (up to 4 threads by default) is shared across pages and
/// each in-flight page can use up to 4 recognizer workers; two pages matched
/// the measured sweet spot on an 8-core host.
pub(crate) const DEFAULT_PAGE_CONCURRENCY: usize = 2;

/// Clamps a requested page concurrency to `1..=available`.
///
/// `0` means `1`, and the host's available parallelism is the upper bound so
/// an accidental huge value cannot try to spawn an unbounded thread count.
fn effective_page_concurrency(requested: usize, available: usize) -> usize {
    requested.max(1).min(available.max(1))
}

/// Options for [`OronoOcr::recognize_pages`] and [`OronoOcr::recognize_pages_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PagesOptions {
    /// Maximum number of page images held in flight at once.
    ///
    /// Defaults to `2`. A value of `0` is treated as `1`, and the effective
    /// value is clamped to the host's available parallelism so a large value
    /// cannot spawn an unbounded number of threads. Pages share the detector's
    /// thread pool while each in-flight page can use up to four recognizer
    /// workers, so keep this close to the host's core count divided by the
    /// recognizer worker count. Backends that serialize inference internally
    /// (such as the `ort` backend) process pages one at a time regardless of
    /// this value.
    ///
    /// The limit applies to page images held in flight by the call itself. An
    /// eagerly materialized collection (for example `Vec<DynamicImage>`) already
    /// holds all of its images in memory regardless of this value.
    pub concurrency: usize,
}

impl Default for PagesOptions {
    fn default() -> Self {
        Self {
            concurrency: DEFAULT_PAGE_CONCURRENCY,
        }
    }
}

impl PagesOptions {
    /// Returns the default options (`concurrency: 2`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the maximum number of pages held in flight (`0` is treated as `1`,
    /// and the effective value is clamped to the host's available parallelism).
    #[must_use]
    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency;
        self
    }
}

impl OronoOcr {
    /// Recognizes every page concurrently and returns one result per page in
    /// input order.
    ///
    /// Each page is processed with [`OronoOcr::recognize_shared`]. A failure on
    /// one page (including `InputTooLarge` or a backend panic) is returned in
    /// that page's slot and does not stop the other pages. An empty input
    /// returns an empty vector.
    ///
    /// The concurrency bound applies to page images held in flight by this
    /// call. An eagerly materialized collection (for example
    /// `Vec<DynamicImage>`) already holds all of its images in memory
    /// regardless of [`PagesOptions::concurrency`].
    ///
    /// Pages run concurrently up to [`PagesOptions::concurrency`] when the
    /// engine's backend supports parallel inference. Backends that serialize
    /// inference internally (such as the `ort` backend) process pages one at a
    /// time regardless of `options.concurrency`.
    pub fn recognize_pages<P, I>(
        &self,
        pages: I,
        options: &PagesOptions,
    ) -> Vec<Result<Vec<TextLine>, OronoError>>
    where
        P: Borrow<DynamicImage> + Send,
        I: IntoIterator<Item = P>,
        I::IntoIter: Send,
    {
        let mut ordered = Vec::new();
        self.recognize_pages_with(pages, options, |index, result| {
            ordered.push((index, result));
            ControlFlow::Continue(())
        });
        ordered.sort_by_key(|(index, _)| *index);
        ordered.into_iter().map(|(_, result)| result).collect()
    }

    /// Recognizes pages concurrently and passes each finished page to `sink`.
    ///
    /// `sink` runs on the calling thread in completion order and receives
    /// `(index, result)` where `index` is the page's position in the input
    /// iterator. Returning [`ControlFlow::Break`] stops new pages from
    /// starting; pages already in flight finish before this call returns and
    /// their results are not passed to the sink. At most
    /// [`PagesOptions::concurrency`] page images are held at once, and the
    /// call does not require `'static` inputs.
    ///
    /// A panic from the page iterator is reported as
    /// [`OronoError::Inference`] for the index that was being fetched, and no
    /// further pages are pulled from the iterator.
    ///
    /// Backends that serialize inference internally (such as the `ort`
    /// backend) process one page at a time and ignore `options.concurrency`.
    pub fn recognize_pages_with<P, I, F>(&self, pages: I, options: &PagesOptions, mut sink: F)
    where
        P: Borrow<DynamicImage> + Send,
        I: IntoIterator<Item = P>,
        I::IntoIter: Send,
        F: FnMut(usize, Result<Vec<TextLine>, OronoError>) -> ControlFlow<()>,
    {
        let concurrency = if self.backend.supports_parallel_pages() {
            let available =
                std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
            effective_page_concurrency(options.concurrency, available)
        } else {
            1
        };
        let source = PageSource::new(pages.into_iter());
        let (result_tx, result_rx) =
            mpsc::channel::<(usize, usize, Result<Vec<TextLine>, OronoError>)>();
        let (go_txs, go_rxs): (Vec<_>, Vec<_>) =
            (0..concurrency).map(|_| mpsc::channel::<()>()).unzip();

        std::thread::scope(|scope| {
            for (worker, go_rx) in go_rxs.into_iter().enumerate() {
                let result_tx = result_tx.clone();
                let source = &source;
                scope.spawn(move || loop {
                    let (index, page) = match PageSource::next_page(source) {
                        PagePull::Page(index, page) => (index, page),
                        PagePull::Stopped => break,
                        PagePull::Panic(index, payload) => {
                            let result = Err(crate::parallel::worker_panic(payload.as_ref()));
                            let _ = result_tx.send((worker, index, result));
                            break;
                        }
                    };
                    let result =
                        crate::parallel::catch_worker(|| self.recognize_shared(page.borrow()))
                            .unwrap_or_else(Err);
                    // Release the page image before handing the result over and
                    // waiting for this worker's next permit: the memory budget
                    // was already released inside `recognize_shared`, so holding
                    // the image longer would keep a page resident for nothing.
                    drop(page);
                    if result_tx.send((worker, index, result)).is_err() {
                        break;
                    }
                    if go_rx.recv().is_err() {
                        break;
                    }
                });
            }
            drop(result_tx);
            let mut go_txs = go_txs;
            let mut stopped = false;
            while let Ok((worker, index, result)) = result_rx.recv() {
                if stopped {
                    continue;
                }
                match sink(index, result) {
                    ControlFlow::Continue(()) => {
                        if let Some(go_tx) = go_txs.get_mut(worker) {
                            let _ = go_tx.send(());
                        }
                    }
                    ControlFlow::Break(()) => {
                        stopped = true;
                        PageSource::stop(&source);
                        // Dropping the senders wakes workers waiting for their
                        // next permit and makes them exit.
                        go_txs.clear();
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::backend::{DetectorLogits, InferenceBackend, RecognizerOutput, VOCAB_SIZE};
    use crate::config::OronoConfig;
    use crate::types::Orientation;

    fn engine(calls: &Arc<AtomicUsize>) -> OronoOcr {
        struct SharedBackend(Arc<AtomicUsize>);
        impl InferenceBackend for SharedBackend {
            fn run_detector(
                &self,
                _x: &[f32],
                _valid: &[bool],
            ) -> Result<DetectorLogits, OronoError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(vec![0.0; 2 * 1024 * 1024].into())
            }

            fn run_recognizer(
                &self,
                _orientation: Orientation,
                batch: usize,
                frames: usize,
                _x: &[f32],
            ) -> Result<RecognizerOutput, OronoError> {
                Ok((frames, vec![0.0; batch * frames * VOCAB_SIZE]).into())
            }
        }
        OronoOcr::from_backend(
            Box::new(SharedBackend(Arc::clone(calls))),
            OronoConfig::default(),
        )
        .expect("valid config must construct")
    }

    fn page() -> DynamicImage {
        DynamicImage::new_rgb8(64, 64)
    }

    struct OverlapBackend {
        active: Mutex<usize>,
        ready: std::sync::Condvar,
        max_active: Arc<AtomicUsize>,
        supports_parallel_pages: bool,
    }

    impl OverlapBackend {
        fn new(supports_parallel_pages: bool) -> (Self, Arc<AtomicUsize>) {
            let max_active = Arc::new(AtomicUsize::new(0));
            (
                Self {
                    active: Mutex::new(0),
                    ready: std::sync::Condvar::new(),
                    max_active: Arc::clone(&max_active),
                    supports_parallel_pages,
                },
                max_active,
            )
        }

        fn engine(self) -> OronoOcr {
            OronoOcr::from_backend(Box::new(self), OronoConfig::default())
                .expect("valid config must construct")
        }

        fn engine_with_config(self, config: OronoConfig) -> OronoOcr {
            OronoOcr::from_backend(Box::new(self), config).expect("valid config must construct")
        }
    }

    impl InferenceBackend for OverlapBackend {
        fn supports_parallel_pages(&self) -> bool {
            self.supports_parallel_pages
        }

        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *active += 1;
            self.max_active.fetch_max(*active, Ordering::SeqCst);
            self.ready.notify_all();
            if *active < 2 {
                let (guard, _) = self
                    .ready
                    .wait_timeout(active, std::time::Duration::from_millis(250))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                active = guard;
            }
            *active -= 1;
            self.ready.notify_all();
            Ok(vec![0.0; 2 * 1024 * 1024].into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            batch: usize,
            frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Ok((frames, vec![0.0; batch * frames * VOCAB_SIZE]).into())
        }
    }

    #[test]
    fn pages_run_concurrently_when_backend_supports_parallel_pages() {
        let (backend, max_active) = OverlapBackend::new(true);
        let engine = backend.engine();
        let pages: Vec<DynamicImage> = (0..2).map(|_| page()).collect();
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            2,
            "pages must overlap when the backend supports parallel pages"
        );
    }

    #[test]
    fn pages_are_serialized_when_backend_does_not_support_parallel_pages() {
        let (backend, max_active) = OverlapBackend::new(false);
        let engine = backend.engine();
        let pages: Vec<DynamicImage> = (0..3).map(|_| page()).collect();
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 3);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            1,
            "pages must not overlap when the backend does not support parallel pages"
        );
    }

    fn one_page_budget() -> usize {
        crate::page_budget::estimated_page_bytes(64, 64)
    }

    #[test]
    fn page_budget_serializes_pages_that_do_not_fit_together() {
        let (backend, max_active) = OverlapBackend::new(true);
        let engine = backend.engine_with_config(
            OronoConfig::default().with_page_memory_budget_bytes(Some(one_page_budget())),
        );
        let pages: Vec<DynamicImage> = (0..2).map(|_| page()).collect();
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            1,
            "a one-page budget must serialize pages"
        );
    }

    #[test]
    fn page_budget_allows_pages_that_fit_together() {
        let (backend, max_active) = OverlapBackend::new(true);
        let engine = backend.engine_with_config(
            OronoConfig::default().with_page_memory_budget_bytes(Some(2 * one_page_budget())),
        );
        let pages: Vec<DynamicImage> = (0..2).map(|_| page()).collect();
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            2,
            "two pages fitting the budget must still overlap"
        );
    }

    #[test]
    fn oversized_pages_run_alone_under_a_small_budget() {
        let (backend, max_active) = OverlapBackend::new(true);
        let engine = backend.engine_with_config(
            OronoConfig::default().with_page_memory_budget_bytes(Some(one_page_budget() - 1)),
        );
        let pages: Vec<DynamicImage> = (0..3).map(|_| page()).collect();
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 3);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            max_active.load(Ordering::SeqCst),
            1,
            "oversized pages reserve the whole budget and run alone"
        );
    }

    #[test]
    fn page_budget_is_released_after_a_worker_panic() {
        struct PanicFirstPage {
            calls: AtomicUsize,
        }

        impl InferenceBackend for PanicFirstPage {
            fn run_detector(
                &self,
                _x: &[f32],
                _valid: &[bool],
            ) -> Result<DetectorLogits, OronoError> {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("first page detector boom");
                }
                Ok(vec![0.0; 2 * 1024 * 1024].into())
            }

            fn run_recognizer(
                &self,
                _orientation: Orientation,
                batch: usize,
                frames: usize,
                _x: &[f32],
            ) -> Result<RecognizerOutput, OronoError> {
                Ok((frames, vec![0.0; batch * frames * VOCAB_SIZE]).into())
            }
        }

        let engine = Arc::new(
            OronoOcr::from_backend(
                Box::new(PanicFirstPage {
                    calls: AtomicUsize::new(0),
                }),
                OronoConfig::default().with_page_memory_budget_bytes(Some(one_page_budget())),
            )
            .expect("valid config must construct"),
        );
        let (tx, rx) = mpsc::channel();
        let worker = {
            let engine = Arc::clone(&engine);
            std::thread::spawn(move || {
                let pages: Vec<DynamicImage> = (0..2).map(|_| page()).collect();
                let results =
                    engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(1));
                tx.send(results).unwrap();
            })
        };
        let results = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("page budget was not released after a worker panic");
        worker.join().unwrap();
        assert_eq!(results.len(), 2);
        assert!(
            matches!(results[0], Err(OronoError::Inference(_))),
            "first page must report the panic: {:?}",
            results[0]
        );
        assert!(results[1].is_ok(), "second page must run after the panic");
    }

    #[test]
    fn effective_concurrency_is_clamped_to_one_and_available_parallelism() {
        for (requested, available, expected) in [
            (0usize, 8usize, 1usize),
            (1, 8, 1),
            (2, 8, 2),
            (4, 4, 4),
            (8, 4, 4),
            (usize::MAX, 8, 8),
            (usize::MAX, 1, 1),
            (2, 0, 1),
        ] {
            assert_eq!(
                effective_page_concurrency(requested, available),
                expected,
                "requested={requested} available={available}"
            );
        }
    }

    #[test]
    fn huge_concurrency_processes_all_pages_without_panicking() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages: Vec<DynamicImage> = (0..4).map(|_| page()).collect();
        let options = PagesOptions::default().with_concurrency(usize::MAX);
        let results = engine.recognize_pages(pages, &options);
        assert_eq!(results.len(), 4);
        assert!(results.iter().all(Result::is_ok));
    }

    struct PanickingBorrowPage {
        panic: bool,
        image: DynamicImage,
    }

    impl Borrow<DynamicImage> for PanickingBorrowPage {
        fn borrow(&self) -> &DynamicImage {
            assert!(!self.panic, "simulated borrow panic");
            &self.image
        }
    }

    #[test]
    fn panicking_borrow_becomes_page_error_without_stopping_others() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages = vec![
            PanickingBorrowPage {
                panic: false,
                image: page(),
            },
            PanickingBorrowPage {
                panic: true,
                image: page(),
            },
            PanickingBorrowPage {
                panic: false,
                image: page(),
            },
        ];
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 3);
        assert!(results[0].is_ok(), "page 0 must succeed");
        match &results[1] {
            Err(OronoError::Inference(message)) => {
                assert!(message.contains("simulated borrow panic"), "{message}");
                assert!(
                    message.contains(crate::parallel::WORKER_PANIC_PREFIX),
                    "{message}"
                );
            }
            other => panic!("expected a worker panic error, got {other:?}"),
        }
        assert!(results[2].is_ok(), "page 2 must succeed");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn stopped_source_yields_no_more_pages() {
        let source = PageSource::new(0..3);
        assert!(matches!(
            PageSource::next_page(&source),
            PagePull::Page(0, 0)
        ));
        PageSource::stop(&source);
        assert!(matches!(PageSource::next_page(&source), PagePull::Stopped));
        assert!(matches!(PageSource::next_page(&source), PagePull::Stopped));
    }

    #[test]
    fn worker_starting_after_stop_takes_no_page() {
        let source = PageSource::new(0..3);
        PageSource::stop(&source);
        let taken = std::thread::scope(|scope| {
            scope
                .spawn(|| PageSource::next_page(&source))
                .join()
                .expect("worker must not panic")
        });
        assert!(matches!(taken, PagePull::Stopped));
    }

    #[test]
    fn stop_does_not_wait_for_a_slow_iterator_and_discards_the_raced_page() {
        struct SlowIter {
            entered: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
            yielded: bool,
        }

        impl Iterator for SlowIter {
            type Item = u8;

            fn next(&mut self) -> Option<u8> {
                if self.yielded {
                    return None;
                }
                self.yielded = true;
                self.entered.send(()).unwrap();
                self.release.recv().unwrap();
                Some(1)
            }
        }

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let source = PageSource::new(SlowIter {
            entered: entered_tx,
            release: release_rx,
            yielded: false,
        });
        std::thread::scope(|scope| {
            let source = &source;
            let puller = scope.spawn(move || PageSource::next_page(source));
            entered_rx.recv().unwrap();
            // Returns immediately even though `next()` is still blocked.
            PageSource::stop(source);
            release_tx.send(()).unwrap();
            assert!(matches!(puller.join().unwrap(), PagePull::Stopped));
        });
    }

    struct PanickingIter {
        nexts: usize,
    }

    impl Iterator for PanickingIter {
        type Item = DynamicImage;

        fn next(&mut self) -> Option<DynamicImage> {
            self.nexts += 1;
            assert!(self.nexts != 2, "iterator boom");
            Some(page())
        }
    }

    #[test]
    fn iterator_panic_becomes_page_error_and_stops_supply() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages = PanickingIter { nexts: 0 };
        let results = engine.recognize_pages(pages, &PagesOptions::default().with_concurrency(2));
        assert_eq!(results.len(), 2);
        assert!(results[0].is_ok(), "page 0 must still succeed");
        match &results[1] {
            Err(OronoError::Inference(message)) => {
                assert!(message.contains("iterator boom"), "{message}");
                assert!(
                    message.contains(crate::parallel::WORKER_PANIC_PREFIX),
                    "{message}"
                );
            }
            other => panic!("expected an iterator panic error, got {other:?}"),
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "no page pulled after panic"
        );
    }

    #[test]
    fn empty_input_returns_empty_results() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages: Vec<DynamicImage> = Vec::new();
        let results = engine.recognize_pages(pages, &PagesOptions::default());
        assert!(results.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn results_preserve_input_order_and_match_serial() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages: Vec<DynamicImage> = (0..5).map(|_| page()).collect();
        let serial: Vec<_> = pages
            .iter()
            .map(|page| engine.recognize_shared(page))
            .collect();
        let results =
            engine.recognize_pages(pages.iter(), &PagesOptions::default().with_concurrency(3));
        assert_eq!(results.len(), serial.len());
        for (index, (result, expected)) in results.iter().zip(&serial).enumerate() {
            let result = result
                .as_ref()
                .unwrap_or_else(|err| panic!("page {index}: {err}"));
            let expected = expected.as_ref().expect("serial page must succeed");
            assert_eq!(result, expected, "page {index}");
        }
    }

    #[test]
    fn oversized_page_fails_without_stopping_the_others() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages = vec![page(), DynamicImage::new_rgb8(65_536, 1), page()];
        let results = engine.recognize_pages(pages, &PagesOptions::default());
        assert_eq!(results.len(), 3);
        assert!(results[0].is_ok());
        assert!(matches!(results[1], Err(OronoError::InputTooLarge { .. })));
        assert!(results[2].is_ok());
    }

    #[test]
    fn break_stops_new_pages_and_waits_for_in_flight_ones() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let pages: Vec<DynamicImage> = (0..6).map(|_| page()).collect();
        let mut seen = Vec::new();
        let options = PagesOptions::default().with_concurrency(2);
        engine.recognize_pages_with(pages.iter(), &options, |index, result| {
            result.expect("page must succeed");
            seen.push(index);
            ControlFlow::Break(())
        });
        assert_eq!(seen.len(), 1, "sink must stop after Break");
        let processed = calls.load(Ordering::SeqCst);
        assert!(
            (1..=2).contains(&processed),
            "only in-flight pages may complete, got {processed}"
        );
    }

    struct TrackedPage {
        image: DynamicImage,
        live: Arc<AtomicUsize>,
    }

    impl Borrow<DynamicImage> for TrackedPage {
        fn borrow(&self) -> &DynamicImage {
            &self.image
        }
    }

    impl Drop for TrackedPage {
        fn drop(&mut self) {
            self.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn held_images_never_exceed_concurrency() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let live = Arc::new(AtomicUsize::new(0));
        let max_live = Arc::new(AtomicUsize::new(0));
        let live_iter = Arc::clone(&live);
        let max_iter = Arc::clone(&max_live);
        let pages = (0..8).map(move |_| {
            let current = live_iter.fetch_add(1, Ordering::SeqCst) + 1;
            max_iter.fetch_max(current, Ordering::SeqCst);
            TrackedPage {
                image: page(),
                live: Arc::clone(&live_iter),
            }
        });
        let options = PagesOptions::default().with_concurrency(2);
        let results = engine.recognize_pages(pages, &options);
        assert_eq!(results.len(), 8);
        assert!(results.iter().all(Result::is_ok));
        assert!(
            max_live.load(Ordering::SeqCst) <= 2,
            "held pages exceeded concurrency: {}",
            max_live.load(Ordering::SeqCst)
        );
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }

    /// The worker drops its page before sending the result and waiting for the
    /// next permit, so a finished page never stays resident during the wait.
    #[test]
    fn finished_page_is_dropped_before_the_worker_waits() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = engine(&calls);
        let live = Arc::new(AtomicUsize::new(0));
        let live_iter = Arc::clone(&live);
        let pages = (0..4).map(move |_| {
            live_iter.fetch_add(1, Ordering::SeqCst);
            TrackedPage {
                image: page(),
                live: Arc::clone(&live_iter),
            }
        });
        let mut live_at_result = Vec::new();
        engine.recognize_pages_with(
            pages,
            &PagesOptions::default().with_concurrency(1),
            |_, result| {
                result.expect("page must succeed");
                live_at_result.push(live.load(Ordering::SeqCst));
                ControlFlow::Continue(())
            },
        );
        assert_eq!(
            live_at_result,
            vec![0, 0, 0, 0],
            "the worker must not keep the finished page while waiting for its next permit"
        );
    }
}
