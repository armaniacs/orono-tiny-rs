//! Shared fixtures for unit tests.
//!
//! Integration tests cannot see this module; they keep their own fixtures or
//! use the public test-support surface.

use crate::backend::VOCAB_SIZE;
use crate::vocab::Vocab;

/// Deterministic pseudo-random values in `[-1, 1)`.
///
/// Only the tract numerical tests use it; other feature combinations would
/// otherwise see it as dead code.
#[cfg_attr(not(feature = "tract"), allow(dead_code))]
pub(crate) fn pseudo_random(len: usize, seed: u64) -> Vec<f32> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        })
        .collect()
}

/// A valid 8,708-entry vocabulary (index 0 is the CTC blank).
pub(crate) fn vocab() -> Vocab {
    let mut entries = vec![String::new(), "あ".to_string()];
    entries.extend((2..VOCAB_SIZE).map(|index| format!("v{index}")));
    let json = serde_json::to_vec(&entries).expect("fixture vocab must serialize");
    Vocab::from_json_bytes(&json).expect("fixture vocab must parse")
}
