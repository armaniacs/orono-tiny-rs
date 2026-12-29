//! CTC greedy decoding with a numerically stable softmax confidence.

use crate::error::OronoError;
use crate::vocab::Vocab;

/// Decodes `steps` rows of `[steps, vocab_size]` logits (blank = index 0).
///
/// Returns the decoded text and the mean maximum softmax probability over the frames
/// that emitted a character (non-blank and different from the previous frame's argmax).
/// A line without emitted characters has confidence `0.0`.
///
/// Returns [`OronoError::Inference`] if any logit is not finite (`NaN` or
/// `±Infinity`). Silently treating such a row as blank would drop characters
/// without telling the caller.
pub(crate) fn greedy_decode(
    logits: &[f32],
    steps: usize,
    vocab_size: usize,
    vocab: &Vocab,
) -> Result<(String, f32), OronoError> {
    let mut prev = 0usize;
    let mut text = String::new();
    let mut confidence_sum = 0f64;
    let mut kept = 0usize;
    for t in 0..steps {
        let row = &logits[t * vocab_size..(t + 1) * vocab_size];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (v, &val) in row.iter().enumerate() {
            if !val.is_finite() {
                return Err(OronoError::Inference(format!(
                    "non-finite logit at step {t}, column {v}"
                )));
            }
            if val > best_val {
                best_val = val;
                best_idx = v;
            }
        }
        if best_idx != 0 && best_idx != prev {
            if let Some(ch) = vocab.get(best_idx) {
                text.push_str(ch);
                confidence_sum += max_softmax_probability(row, best_val);
                kept += 1;
            }
        }
        prev = best_idx;
    }
    if kept == 0 {
        return Ok((text, 0.0));
    }
    let mean = (confidence_sum / kept as f64) as f32;
    Ok((text, mean.clamp(0.0, 1.0)))
}

/// Logit gap below which a `exp(l - max)` term is too small to affect the
/// softmax denominator at `f32` precision.
///
/// Every row has a largest term of `exp(0) = 1`, so the total omitted weight is
/// at most `VOCAB_SIZE * exp(SOFTMAX_EXP_CUTOFF)` (`8708 * exp(-28) < 6.1e-9`),
/// far below half an `f32` ULP relative to the denominator. Skipping those
/// terms avoids most of the 8,708 `exp` calls for peaked recognizer logits while
/// keeping the confidence within the same four-ULP bound as the `f32::exp`
/// error. The equivalence test pins that bound, including rows whose tail falls
/// below the cutoff.
const SOFTMAX_EXP_CUTOFF: f32 = -28.0;

/// Probability of the argmax class: `1 / sum(exp(l - max))`, safe for extreme logits.
///
/// `f32::exp` is sufficient here because this value only feeds the confidence,
/// never the decoded text: argmax and CTC collapsing compare raw logits. The
/// equivalence test bounds the difference from the `f64::exp` reference path by
/// four ULP of `f32`, scaled by the confidence magnitude
/// (`4 * f32::EPSILON * confidence`), which covers the few-ULP error of
/// `f32::exp` plus the single rounding of the mean to `f32`.
///
/// A guard keeps the probability finite for extreme finite logits; non-finite
/// logits are rejected by [`greedy_decode`] before this function is called.
fn max_softmax_probability(row: &[f32], max: f32) -> f64 {
    let mut sum = 0.0f64;
    for &l in row {
        let diff = l - max;
        if diff >= SOFTMAX_EXP_CUTOFF {
            sum += f64::from(diff.exp());
        }
    }
    let p = 1.0 / sum;
    if p.is_finite() {
        p
    } else {
        0.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::backend::VOCAB_SIZE;

    pub(crate) fn test_vocab() -> Vocab {
        let mut entries = vec![String::new()];
        entries.extend((1..VOCAB_SIZE).map(|i| format!("<{i}>")));
        Vocab::from_json_bytes(&serde_json::to_vec(&entries).unwrap()).unwrap()
    }

    fn logits(steps: &[usize], peak: f32) -> Vec<f32> {
        let mut out = vec![0f32; steps.len() * VOCAB_SIZE];
        for (t, &idx) in steps.iter().enumerate() {
            out[t * VOCAB_SIZE + idx] = peak;
        }
        out
    }

    /// Four ULP of `f32` at the magnitude of the values being compared.
    ///
    /// `f32::EPSILON` is the spacing at 1.0, so the absolute bound scales with the
    /// confidence: near `0.01` the allowed difference is about 100x smaller than
    /// near `1.0`. This covers the few-ULP error of `f32::exp` plus the rounding of
    /// the mean to `f32` (0.5 ULP), and fails for any larger relative drift.
    fn ulp_bound(scale: f64) -> f64 {
        4.0 * f64::from(f32::EPSILON) * scale
    }

    #[test]
    fn repeated_frames_collapse_and_blank_separates_repeats() {
        let vocab = test_vocab();
        let (text, _) =
            greedy_decode(&logits(&[1, 1, 0, 2, 3], 9.0), 5, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!(text, "<1><2><3>");
        let (text, _) = greedy_decode(&logits(&[1, 0, 1], 9.0), 3, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!(text, "<1><1>");
    }

    #[test]
    fn all_blank_yields_empty_text_and_zero_confidence() {
        let vocab = test_vocab();
        let (text, conf) = greedy_decode(&logits(&[0, 0, 0], 9.0), 3, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!((text.as_str(), conf), ("", 0.0));
        let (text, conf) =
            greedy_decode(&vec![0.0; 2 * VOCAB_SIZE], 2, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!((text.as_str(), conf), ("", 0.0));
        assert_eq!(
            greedy_decode(&[], 0, VOCAB_SIZE, &vocab).unwrap(),
            (String::new(), 0.0)
        );
    }

    #[test]
    fn confidence_is_the_mean_max_softmax_of_emitted_frames_only() {
        let vocab = test_vocab();
        // Blank frames with a huge peak must not enter the average.
        let data = logits(&[0, 5, 0], 20.0);
        let (text, conf) = greedy_decode(&data, 3, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!(text, "<5>");
        let expected = 1.0 / (1.0 + (VOCAB_SIZE as f64 - 1.0) * (-20f64).exp());
        let bound = ulp_bound(f64::from(conf).abs().max(expected));
        assert!(
            (f64::from(conf) - expected).abs() <= bound,
            "{conf} vs {expected} (bound {bound})"
        );
    }

    /// Independent `f64::exp` reference decoder.
    ///
    /// Argmax and CTC collapsing are intentionally duplicated instead of shared so
    /// the two implementations cross-check each other. The only intended numeric
    /// difference is the precision of `exp` in the confidence; a bug that is
    /// identical in both copies would not be detected here, which is out of scope
    /// for this test (its purpose is the `exp` precision bound).
    fn reference_greedy_decode(
        logits: &[f32],
        steps: usize,
        vocab_size: usize,
        vocab: &Vocab,
    ) -> (String, f32) {
        let mut prev = 0usize;
        let mut text = String::new();
        let mut confidence_sum = 0f64;
        let mut kept = 0usize;
        for t in 0..steps {
            let row = &logits[t * vocab_size..(t + 1) * vocab_size];
            let mut best_idx = 0usize;
            let mut best_val = row[0];
            for (v, &val) in row.iter().enumerate().skip(1) {
                if val > best_val {
                    best_val = val;
                    best_idx = v;
                }
            }
            if best_idx != 0 && best_idx != prev {
                if let Some(ch) = vocab.get(best_idx) {
                    text.push_str(ch);
                    let sum: f64 = row.iter().map(|&l| f64::from(l - best_val).exp()).sum();
                    let p = 1.0 / sum;
                    confidence_sum += if p.is_finite() { p } else { 0.0 };
                    kept += 1;
                }
            }
            prev = best_idx;
        }
        if kept == 0 {
            return (text, 0.0);
        }
        let mean = (confidence_sum / kept as f64) as f32;
        (text, mean.clamp(0.0, 1.0))
    }

    fn pseudo_random_f32(state: &mut u64) -> f32 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let unit = ((*state >> 32) as f32) / (u32::MAX as f32);
        unit * 20.0 - 10.0
    }

    #[test]
    fn decode_matches_reference_on_random_and_extreme_logits() {
        let vocab = test_vocab();
        for steps in [1usize, 2, 17, 200] {
            let mut state = 0x9e37_79b9_7f4a_7c15u64 ^ steps as u64;
            let mut data = vec![0.0f32; steps * VOCAB_SIZE];
            for value in &mut data {
                *value = pseudo_random_f32(&mut state);
            }
            let (text, confidence) = greedy_decode(&data, steps, VOCAB_SIZE, &vocab).unwrap();
            let (reference_text, reference_confidence) =
                reference_greedy_decode(&data, steps, VOCAB_SIZE, &vocab);
            // Text equality also covers BDD scenario 3: `exp` precision can only
            // move the confidence, never argmax or CTC collapsing.
            assert_eq!(text, reference_text, "steps={steps}");
            let delta = (f64::from(confidence) - f64::from(reference_confidence)).abs();
            let bound = ulp_bound(
                f64::from(confidence)
                    .abs()
                    .max(f64::from(reference_confidence).abs()),
            );
            assert!(
                delta <= bound,
                "steps={steps}: {confidence} vs {reference_confidence} (delta {delta}, bound {bound})"
            );
        }

        let mut row = vec![1e30f32; VOCAB_SIZE];
        row[7] = 1e30;
        let (text, confidence) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab).unwrap();
        let (reference_text, reference_confidence) =
            reference_greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
        assert_eq!(text, reference_text);
        let delta = (f64::from(confidence) - f64::from(reference_confidence)).abs();
        let bound = ulp_bound(
            f64::from(confidence)
                .abs()
                .max(f64::from(reference_confidence).abs()),
        );
        assert!(
            delta <= bound,
            "peak=1e30: {confidence} vs {reference_confidence} (delta {delta}, bound {bound})"
        );
    }

    /// PBI-31 policy A: non-finite logits are rejected instead of silently
    /// dropping characters or poisoning the confidence.
    #[test]
    fn nonfinite_rows_are_rejected() {
        let vocab = test_vocab();

        let assert_rejected = |row: &[f32]| {
            assert!(
                greedy_decode(row, 1, VOCAB_SIZE, &vocab).is_err(),
                "a non-finite row must be rejected"
            );
        };

        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[0] = f32::NAN;
        row[5] = 9.0;
        let err = greedy_decode(&row, 1, VOCAB_SIZE, &vocab).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)));
        assert!(
            format!("{err}").contains("non-finite logit at step 0, column 0"),
            "{err}"
        );

        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[3] = f32::NAN;
        row[5] = 9.0;
        assert_rejected(&row);

        let row = vec![f32::NAN; VOCAB_SIZE];
        assert_rejected(&row);

        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[3] = f32::INFINITY;
        assert_rejected(&row);

        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[3] = f32::NEG_INFINITY;
        assert_rejected(&row);
    }

    #[test]
    #[ignore = "manual microbenchmark: cargo test --release --lib recognize::ctc::tests::bench_decode -- --ignored --nocapture"]
    fn bench_decode() {
        let vocab = test_vocab();
        let steps = 200usize;
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut data = vec![0.0f32; steps * VOCAB_SIZE];
        for value in &mut data {
            *value = pseudo_random_f32(&mut state);
        }
        // Warm both paths before timing.
        std::hint::black_box(reference_greedy_decode(&data, steps, VOCAB_SIZE, &vocab));
        std::hint::black_box(greedy_decode(&data, steps, VOCAB_SIZE, &vocab).unwrap());

        let mut reference_time = std::time::Duration::ZERO;
        let mut optimized_time = std::time::Duration::ZERO;
        let mut checksum = 0.0f32;
        for _ in 0..20 {
            let start = std::time::Instant::now();
            let (text, confidence) = reference_greedy_decode(&data, steps, VOCAB_SIZE, &vocab);
            reference_time += start.elapsed();
            std::hint::black_box(&text);
            checksum += confidence;

            let start = std::time::Instant::now();
            let (text, confidence) = greedy_decode(&data, steps, VOCAB_SIZE, &vocab).unwrap();
            optimized_time += start.elapsed();
            std::hint::black_box(&text);
            checksum += confidence;
        }
        eprintln!(
            "bench_decode: reference={reference_time:?} ({:?}/decode), optimized={optimized_time:?} ({:?}/decode), speedup={:.3}x, checksum={checksum}",
            reference_time / 20,
            optimized_time / 20,
            reference_time.as_secs_f64() / optimized_time.as_secs_f64(),
        );
    }

    #[test]
    fn skipped_softmax_tail_stays_within_the_four_ulp_bound() {
        let vocab = test_vocab();
        // Peaked rows where most of the vocabulary is far below the maximum, so
        // the cutoff path is actually taken.
        for tail in [-29.0f32, -40.0, -100.0, -1e30] {
            for count in [1usize, 1_000, VOCAB_SIZE] {
                let mut row = vec![-1e30f32; VOCAB_SIZE];
                row[7] = 0.0;
                for (index, value) in row.iter_mut().enumerate().take(count) {
                    if index != 7 {
                        *value = tail;
                    }
                }
                let (text, confidence) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab).unwrap();
                let (reference_text, reference_confidence) =
                    reference_greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
                assert_eq!(text, reference_text, "tail={tail} count={count}");
                let delta = (f64::from(confidence) - f64::from(reference_confidence)).abs();
                let bound = ulp_bound(
                    f64::from(confidence)
                        .abs()
                        .max(f64::from(reference_confidence).abs()),
                );
                assert!(
                    delta <= bound,
                    "tail={tail} count={count}: {confidence} vs {reference_confidence} (delta {delta}, bound {bound})"
                );
            }
        }
    }

    #[test]
    fn extreme_finite_logits_do_not_overflow_or_produce_nan() {
        let vocab = test_vocab();
        let mut row = vec![-1e30f32; VOCAB_SIZE];
        row[7] = 1e30;
        let (text, conf) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab).unwrap();
        assert_eq!(text, "<7>");
        assert!(conf.is_finite() && (0.0..=1.0).contains(&conf));
    }
}
