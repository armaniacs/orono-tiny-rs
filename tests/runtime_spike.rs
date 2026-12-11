//! Phase 0 Spike tests:
//! - Unit/boundary tests for ONNX I/O contract shapes and numerical parity metrics (always run in CI).
//! - Real-model `#[ignore]` integration tests gated on `ORONO_MODELS_DIR` (local / manual execution).

#[cfg(feature = "tract")]
const KOUME_SIZE: usize = 1024;
#[cfg(feature = "tract")]
const SHORT_SIDE: usize = 64;
const FRAME_WIDTH: usize = 16;
#[cfg(feature = "tract")]
const VOCAB_SIZE: usize = 8708;

fn kibinago_output_steps(length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    ((length - 1) / 2 / 2 / 2 / 2) + 1
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> Result<f32, String> {
    if a.len() != b.len() {
        return Err(format!("length mismatch: {} vs {}", a.len(), b.len()));
    }
    Ok(a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0_f32, f32::max))
}

fn argmax_match_rate(a: &[f32], b: &[f32], steps: usize, classes: usize) -> Result<f64, String> {
    if classes == 0 {
        return Err("classes must be > 0".to_string());
    }
    let expected = steps
        .checked_mul(classes)
        .ok_or_else(|| "dimension overflow".to_string())?;
    if a.len() < expected || b.len() < expected {
        return Err(format!(
            "buffer too small for {steps}x{classes}: {} vs {}",
            a.len(),
            b.len()
        ));
    }
    if steps == 0 {
        return Ok(1.0);
    }
    let mut matches = 0usize;
    for t in 0..steps {
        let row_a = &a[t * classes..(t + 1) * classes];
        let row_b = &b[t * classes..(t + 1) * classes];
        let arg_a = row_a
            .iter()
            .enumerate()
            .max_by(|(_, x), (_, y)| x.total_cmp(y))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let arg_b = row_b
            .iter()
            .enumerate()
            .max_by(|(_, x), (_, y)| x.total_cmp(y))
            .map(|(i, _)| i)
            .unwrap_or(0);
        if arg_a == arg_b {
            matches += 1;
        }
    }
    Ok(matches as f64 / steps as f64)
}

fn character_error_rate(reference: &str, hypothesis: &str) -> f64 {
    let ref_chars: Vec<char> = reference.chars().collect();
    let hyp_chars: Vec<char> = hypothesis.chars().collect();
    if ref_chars.is_empty() {
        return if hyp_chars.is_empty() { 0.0 } else { 1.0 };
    }
    let m = ref_chars.len();
    let n = hyp_chars.len();
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(ref_chars[i - 1] != hyp_chars[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n] as f64 / m as f64
}

#[test]
fn kibinago_steps_formula_boundary_values() {
    assert_eq!(kibinago_output_steps(0), 0);
    assert_eq!(kibinago_output_steps(1), 1);
    assert_eq!(kibinago_output_steps(15), 1);
    assert_eq!(kibinago_output_steps(16), 1);
    assert_eq!(kibinago_output_steps(17), 2);
    assert_eq!(kibinago_output_steps(4 * FRAME_WIDTH), 4);
    assert_eq!(kibinago_output_steps(8 * FRAME_WIDTH), 8);
    assert_eq!(kibinago_output_steps(16 * FRAME_WIDTH), 16);
    assert_eq!(kibinago_output_steps(32 * FRAME_WIDTH), 32);
}

#[test]
fn max_abs_diff_boundaries() {
    assert_eq!(max_abs_diff(&[], &[]).unwrap(), 0.0);
    assert!((max_abs_diff(&[1.0, -2.5, 3.0], &[1.0, -2.0, 2.75]).unwrap() - 0.5).abs() < 1e-6);
    assert!(max_abs_diff(&[1.0], &[1.0, 2.0]).is_err());
}

#[test]
fn argmax_match_rate_boundaries() {
    assert_eq!(argmax_match_rate(&[], &[], 0, 4).unwrap(), 1.0);
    assert!(argmax_match_rate(&[0.0], &[0.0], 1, 0).is_err());
    assert!(argmax_match_rate(&[0.0, 1.0], &[0.0], 1, 2).is_err());

    // 2 steps, 3 classes: step 0 matches (idx 2), step 1 mismatches (idx 0 vs idx 1)
    let a = [0.1, 0.2, 0.9, 0.8, 0.2, 0.1];
    let b = [0.0, 0.1, 0.5, 0.1, 0.9, 0.2];
    assert!((argmax_match_rate(&a, &b, 2, 3).unwrap() - 0.5).abs() < 1e-9);
}

#[test]
fn cer_boundaries() {
    assert_eq!(character_error_rate("", ""), 0.0);
    assert_eq!(character_error_rate("", "あ"), 1.0);
    assert_eq!(character_error_rate("日本語", "日本語"), 0.0);
    assert!((character_error_rate("吾輩は猫", "吾輩け猫") - 0.25).abs() < 1e-9);
}

#[cfg(feature = "tract")]
#[test]
#[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
fn tract_real_models_match_onnx_io_contract_shapes() {
    use std::path::PathBuf;
    use tract_onnx::prelude::*;

    let models_dir = std::env::var("ORONO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"));
    assert!(
        models_dir.exists(),
        "models directory not found: {}",
        models_dir.display()
    );

    // 1. Koume detector (pruned to `text_logits` output index 2)
    let mut koume = tract_onnx::onnx()
        .model_for_path(models_dir.join("koume_int8_light.onnx"))
        .expect("load koume");
    koume
        .set_input_fact(0, f32::fact([1, 3, KOUME_SIZE, KOUME_SIZE]).into())
        .expect("koume x fact");
    koume
        .set_input_fact(1, bool::fact([1, KOUME_SIZE, KOUME_SIZE]).into())
        .expect("koume valid fact");
    let tl_outlet = koume.output_outlets().expect("koume outputs")[2];
    koume
        .select_output_outlets(&[tl_outlet])
        .expect("select text_logits");
    let koume_plan = koume
        .into_optimized()
        .expect("optimize koume")
        .into_runnable()
        .expect("runnable koume");

    let x = tract_ndarray::Array4::<f32>::zeros((1, 3, KOUME_SIZE, KOUME_SIZE)).into_tensor();
    let valid = tract_ndarray::Array3::from_elem((1, KOUME_SIZE, KOUME_SIZE), true).into_tensor();
    let out = koume_plan
        .run(tvec!(x.into(), valid.into()))
        .expect("run koume");
    assert_eq!(out[0].shape(), &[1, 2, KOUME_SIZE, KOUME_SIZE]);

    // 2. Kibinago vertical & horizontal (native symbolic axes, frames = 8, batch = 2)
    let batch = 2usize;
    let frames = 8usize;
    let length = frames * FRAME_WIDTH;
    let expected_steps = kibinago_output_steps(length);

    for (filename, vertical) in [
        ("kibinago_v_int8.onnx", true),
        ("kibinago_h_int8.onnx", false),
    ] {
        let model = tract_onnx::onnx()
            .model_for_path(models_dir.join(filename))
            .unwrap_or_else(|e| panic!("load {filename}: {e:?}"));
        let plan = model
            .into_optimized()
            .unwrap_or_else(|e| panic!("optimize {filename}: {e:?}"))
            .into_runnable()
            .unwrap_or_else(|e| panic!("runnable {filename}: {e:?}"));

        let shape4 = if vertical {
            (batch, 1, length, SHORT_SIDE)
        } else {
            (batch, 1, SHORT_SIDE, length)
        };
        let input = tract_ndarray::Array4::<f32>::zeros(shape4).into_tensor();
        let out = plan
            .run(tvec!(input.into()))
            .unwrap_or_else(|e| panic!("run {filename}: {e:?}"));
        assert_eq!(out[0].shape(), &[batch, expected_steps, VOCAB_SIZE]);
    }
}
