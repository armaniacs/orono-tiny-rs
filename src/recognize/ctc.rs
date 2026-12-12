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
/// `f32::exp` is sufficient here: the final confidence is stored as `f32`, and
/// the equivalence test bounds the difference from the previous `f64` path.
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
        assert!(
            (f64::from(conf) - expected).abs() < 1e-6,
            "{conf} vs {expected}"
        );
    }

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
            assert_eq!(text, reference_text, "steps={steps}");
            assert!(
                (f64::from(confidence) - f64::from(reference_confidence)).abs() <= 1e-6,
                "steps={steps}: {confidence} vs {reference_confidence}"
            );
        }

        for peak in [1e30f32, f32::INFINITY, f32::NEG_INFINITY] {
            let mut row = vec![peak; VOCAB_SIZE];
            row[7] = 1e30;
            let (text, confidence) = greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
            let (reference_text, reference_confidence) =
                reference_greedy_decode(&row, 1, VOCAB_SIZE, &vocab);
            assert_eq!(text, reference_text);
            assert!((f64::from(confidence) - f64::from(reference_confidence)).abs() <= 1e-6);
        }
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
