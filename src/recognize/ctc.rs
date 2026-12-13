//! CTC greedy decoding with a numerically stable softmax confidence.

use crate::vocab::Vocab;

/// Decodes `steps` rows of `[steps, vocab_size]` logits (blank = index 0).
///
/// Returns the decoded text and the mean maximum softmax probability over the frames
/// that emitted a character (non-blank and different from the previous frame's argmax).
/// A line without emitted characters has confidence `0.0`.
pub(crate) fn greedy_decode(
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
                confidence_sum += max_softmax_probability(row, best_val);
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

/// Probability of the argmax class: `1 / sum(exp(l - max))`, safe for extreme logits.
///
/// `f32::exp` is sufficient here because this value only feeds the confidence,
/// never the decoded text: argmax and CTC collapsing compare raw logits. The
/// equivalence test bounds the difference from the `f64::exp` reference path by
/// four ULP of `f32`, scaled by the confidence magnitude
/// (`4 * f32::EPSILON * confidence`), which covers the few-ULP error of
/// `f32::exp` plus the single rounding of the mean to `f32`.
///
/// A row containing `NaN` yields a non-finite probability and is mapped to `0.0`.
fn max_softmax_probability(row: &[f32], max: f32) -> f64 {
    let sum: f64 = row.iter().map(|&l| f64::from((l - max).exp())).sum();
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
        let (text, _) = greedy_decode(&logits(&[1, 1, 0, 2, 3], 9.0), 5, VOCAB_SIZE, &vocab);
        assert_eq!(text, "<1><2><3>");
        let (text, _) = greedy_decode(&logits(&[1, 0, 1], 9.0), 3, VOCAB_SIZE, &vocab);
        assert_eq!(text, "<1><1>");
    }

    #[test]
    fn all_blank_yields_empty_text_and_zero_confidence() {
        let vocab = test_vocab();
        let (text, conf) = greedy_decode(&logits(&[0, 0, 0], 9.0), 3, VOCAB_SIZE, &vocab);
        assert_eq!((text.as_str(), conf), ("", 0.0));
        let (text, conf) = greedy_decode(&vec![0.0; 2 * VOCAB_SIZE], 2, VOCAB_SIZE, &vocab);
        assert_eq!((text.as_str(), conf), ("", 0.0));
        assert_eq!(
            greedy_decode(&[], 0, VOCAB_SIZE, &vocab),
            (String::new(), 0.0)
        );
    }

    #[test]
    fn confidence_is_the_mean_max_softmax_of_emitted_frames_only() {
        let vocab = test_vocab();
        // Blank frames with a huge peak must not enter the average.
        let data = logits(&[0, 5, 0], 20.0);
        let (text, conf) = greedy_decode(&data, 3, VOCAB_SIZE, &vocab);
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
            let (text, confidence) = greedy_decode(&data, steps, VOCAB_SIZE, &vocab);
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

        for peak in [1e30f32, f32::INFINITY, f32::NEG_INFINITY] {
            let mut row = vec![peak; VOCAB_SIZE];
            row[7] = 1e30;
            let (text, confidence) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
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
                "peak={peak}: {confidence} vs {reference_confidence} (delta {delta}, bound {bound})"
            );
        }
    }

    /// Pins the current behavior for rows containing `NaN`.
    ///
    /// `val > NaN` is always false, so a leading `NaN` silently drops the
    /// character, and `exp(NaN - max)` poisons the frame confidence to `0.0`.
    /// Whether NaN logits should be rejected (`OronoError`) or treated as `-inf`
    /// is a follow-up decision, not part of this test.
    #[test]
    fn nan_rows_pin_current_behavior() {
        let vocab = test_vocab();

        // Leading NaN: argmax stays at the initial index 0 (blank).
        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[0] = f32::NAN;
        row[5] = 9.0;
        let (text, conf) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
        assert_eq!(
            (text.as_str(), conf),
            ("", 0.0),
            "leading NaN decodes as blank"
        );

        // NaN elsewhere: the finite peak still wins argmax, but the softmax
        // denominator becomes NaN and the guard maps the confidence to 0.0 even
        // though a character was emitted.
        let mut row = vec![0.0f32; VOCAB_SIZE];
        row[3] = f32::NAN;
        row[5] = 9.0;
        let (text, conf) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
        assert_eq!(
            (text.as_str(), conf),
            ("<5>", 0.0),
            "NaN poisons the frame confidence"
        );

        // All NaN: blank wins, empty text, zero confidence.
        let row = vec![f32::NAN; VOCAB_SIZE];
        let (text, conf) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
        assert_eq!(
            (text.as_str(), conf),
            ("", 0.0),
            "all-NaN row decodes as blank"
        );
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
        std::hint::black_box(greedy_decode(&data, steps, VOCAB_SIZE, &vocab));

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
            let (text, confidence) = greedy_decode(&data, steps, VOCAB_SIZE, &vocab);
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
    fn extreme_logits_do_not_overflow_or_produce_nan() {
        let vocab = test_vocab();
        let mut row = vec![-1e30f32; VOCAB_SIZE];
        row[7] = 1e30;
        let (text, conf) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
        assert_eq!(text, "<7>");
        assert!(conf.is_finite() && (0.0..=1.0).contains(&conf));
        let mut inf_row = vec![0f32; VOCAB_SIZE];
        inf_row[3] = f32::INFINITY;
        let (_, conf) = greedy_decode(&inf_row, 1, VOCAB_SIZE, &vocab);
        assert!(conf.is_finite() && (0.0..=1.0).contains(&conf));
    }
}
