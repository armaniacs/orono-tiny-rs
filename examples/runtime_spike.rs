//! Phase 0 Spike CLI: inspects `tract-onnx` and optional `ort` compatibility,
//! dynamic `frames` behavior, numerical parity vs Python `onnxruntime`, and CPU latency
//! on the three Orono Tiny INT8 ONNX models.
//!
//! Usage:
//!   ORONO_MODELS_DIR=./orono-tiny-models cargo run --release --example runtime_spike
//!   ORONO_MODELS_DIR=./orono-tiny-models ORONO_SPIKE_REF_DIR=/path/to/spike_ref \
//!     ORT_DYLIB_PATH=/path/to/libonnxruntime.dylib \
//!     cargo run --release --features ort --example runtime_spike

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(feature = "tract", feature = "ort"))]
use std::time::Instant;

const VOCAB_SIZE: usize = 8708;
#[cfg(any(feature = "tract", feature = "ort"))]
const KOUME_SIZE: usize = 1024;
#[cfg(any(feature = "tract", feature = "ort"))]
const FRAME_WIDTH: usize = 16;
#[cfg(any(feature = "tract", feature = "ort"))]
const SHORT_SIDE: usize = 64;
#[cfg(any(feature = "tract", feature = "ort"))]
const TEST_FRAMES: [usize; 4] = [4, 8, 16, 32];

#[cfg(any(feature = "tract", feature = "ort"))]
fn kibinago_output_steps(length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    ((length - 1) / 2 / 2 / 2 / 2) + 1
}

#[cfg(any(feature = "tract", feature = "ort"))]
fn read_f32_bin(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if bytes.len() % 4 != 0 {
        return Err(format!(
            "invalid f32 binary length {} in {}",
            bytes.len(),
            path.display()
        ));
    }
    let (chunks, _) = bytes.as_chunks::<4>();
    Ok(chunks.iter().map(|&c| f32::from_le_bytes(c)).collect())
}

fn load_vocab(path: &Path) -> Result<Vec<String>, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let trimmed = raw.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err("vocab.json must be a JSON array".to_string());
    }
    let mut entries = Vec::with_capacity(VOCAB_SIZE);
    let mut chars = trimmed[1..trimmed.len() - 1].chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            chars.next();
            continue;
        }
        if c != '"' {
            return Err(format!("unexpected token '{c}' in vocab.json"));
        }
        chars.next();
        let mut s = String::new();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => break,
                '\\' => {
                    let esc = chars
                        .next()
                        .ok_or_else(|| "unterminated escape in vocab.json".to_string())?;
                    match esc {
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        '/' => s.push('/'),
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        'u' => {
                            let hex: String = chars.by_ref().take(4).collect();
                            let code = u16::from_str_radix(&hex, 16)
                                .map_err(|e| format!("invalid \\u{hex}: {e}"))?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if chars.next() != Some('\\') || chars.next() != Some('u') {
                                    return Err("expected low surrogate in vocab.json".to_string());
                                }
                                let low_hex: String = chars.by_ref().take(4).collect();
                                let low = u16::from_str_radix(&low_hex, 16).map_err(|e| {
                                    format!("invalid low surrogate \\u{low_hex}: {e}")
                                })?;
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                let scalar = char::from_u32(cp)
                                    .ok_or_else(|| format!("invalid surrogate scalar {cp:#x}"))?;
                                s.push(scalar);
                            } else {
                                let scalar = char::from_u32(code as u32)
                                    .ok_or_else(|| format!("invalid unicode scalar {code:#x}"))?;
                                s.push(scalar);
                            }
                        }
                        other => return Err(format!("unsupported escape \\{other} in vocab.json")),
                    }
                }
                other => s.push(other),
            }
        }
        entries.push(s);
    }
    Ok(entries)
}

#[cfg(any(feature = "tract", feature = "ort"))]
fn ctc_greedy_decode(logits: &[f32], steps: usize, vocab: &[String]) -> String {
    let mut out = String::new();
    let mut prev = 0usize;
    for t in 0..steps {
        let row = &logits[t * VOCAB_SIZE..(t + 1) * VOCAB_SIZE];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (i, &v) in row.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        if best_idx != 0 && best_idx != prev {
            if let Some(ch) = vocab.get(best_idx) {
                out.push_str(ch);
            }
        }
        prev = best_idx;
    }
    out
}

#[cfg(any(feature = "tract", feature = "ort"))]
fn max_abs_diff(a: &[f32], b: &[f32]) -> Result<f32, String> {
    if a.len() != b.len() {
        return Err(format!("length mismatch: {} vs {}", a.len(), b.len()));
    }
    Ok(a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0_f32, f32::max))
}

#[cfg(any(feature = "tract", feature = "ort"))]
fn argmax_match_rate(a: &[f32], b: &[f32], steps: usize, classes: usize) -> Result<f64, String> {
    let expected = steps * classes;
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

#[cfg(any(feature = "tract", feature = "ort"))]
fn binary_mask_match_rate(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let matches = a
        .iter()
        .zip(b.iter())
        .filter(|(&x, &y)| (x > 0.0) == (y > 0.0))
        .count();
    matches as f64 / a.len() as f64
}

#[cfg(any(feature = "tract", feature = "ort"))]
fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

#[cfg(feature = "tract")]
fn run_tract_spike(models_dir: &Path, ref_dir: Option<&Path>, vocab: &[String]) {
    use std::collections::HashMap;
    use tract_onnx::prelude::*;

    println!("\n=== [tract-onnx] Phase 0 Spike ===");

    // 1. Koume detector (full outputs vs pruned to `text_logits` output index 2 only)
    let koume_path = models_dir.join("koume_int8_light.onnx");
    let koume_x: Vec<f32> = ref_dir
        .and_then(|d| read_f32_bin(&d.join("koume_x.f32")).ok())
        .unwrap_or_else(|| vec![0.0_f32; 3 * KOUME_SIZE * KOUME_SIZE]);
    let koume_valid = vec![true; KOUME_SIZE * KOUME_SIZE];
    let koume_ref = ref_dir.and_then(|d| read_f32_bin(&d.join("koume_text_logits_pyort.f32")).ok());

    for (label, prune_text_logits_only) in [("full-outputs", false), ("text_logits-only", true)] {
        let t0 = Instant::now();
        struct KoumeBench {
            opt_nodes: usize,
            shape: Vec<usize>,
            data: Vec<f32>,
            opt_ms: f64,
            med_ms: f64,
        }
        let res = (|| -> TractResult<KoumeBench> {
            let mut model = tract_onnx::onnx().model_for_path(&koume_path)?;
            model.set_input_fact(0, f32::fact([1, 3, KOUME_SIZE, KOUME_SIZE]).into())?;
            model.set_input_fact(1, bool::fact([1, KOUME_SIZE, KOUME_SIZE]).into())?;
            if prune_text_logits_only {
                let text_logits_outlet = model.output_outlets()?[2];
                model.select_output_outlets(&[text_logits_outlet])?;
            }
            let load_opt_start = Instant::now();
            let optimized = model.into_optimized()?;
            let opt_nodes = optimized.nodes.len();
            let runnable = optimized.into_runnable()?;
            let opt_ms = load_opt_start.elapsed().as_secs_f64() * 1000.0;

            let x_tensor = tract_ndarray::Array4::from_shape_vec(
                (1, 3, KOUME_SIZE, KOUME_SIZE),
                koume_x.clone(),
            )
            .expect("valid koume x shape")
            .into_tensor();
            let valid_tensor = tract_ndarray::Array3::from_shape_vec(
                (1, KOUME_SIZE, KOUME_SIZE),
                koume_valid.clone(),
            )
            .expect("valid koume mask shape")
            .into_tensor();

            let out_idx = if prune_text_logits_only { 0 } else { 2 };
            let _ = runnable.run(tvec!(x_tensor.clone().into(), valid_tensor.clone().into()))?;
            let mut times = Vec::new();
            let mut last_shape = Vec::new();
            let mut last_data = Vec::new();
            for _ in 0..3 {
                let r0 = Instant::now();
                let outputs =
                    runnable.run(tvec!(x_tensor.clone().into(), valid_tensor.clone().into()))?;
                times.push(r0.elapsed().as_secs_f64() * 1000.0);
                let tl = outputs[out_idx].to_plain_array_view::<f32>()?;
                last_shape = tl.shape().to_vec();
                last_data = tl.iter().copied().collect();
            }
            Ok(KoumeBench {
                opt_nodes,
                shape: last_shape,
                data: last_data,
                opt_ms,
                med_ms: median_ms(times),
            })
        })();

        match res {
            Ok(KoumeBench {
                opt_nodes,
                shape,
                data,
                opt_ms,
                med_ms,
            }) => {
                let total_load_ms = t0.elapsed().as_secs_f64() * 1000.0;
                print!(
                    "  [PASS] koume ({label}, nodes={opt_nodes}): shape={shape:?}, opt={opt_ms:.1}ms, infer_median={med_ms:.1}ms (total={total_load_ms:.1}ms)"
                );
                if let Some(ref_tl) = &koume_ref {
                    let diff = max_abs_diff(&data, ref_tl).unwrap_or(f32::NAN);
                    let mask_rate = binary_mask_match_rate(&data, ref_tl);
                    print!(
                        ", max_abs_diff={diff:.4}, mask_match={:.4}%",
                        mask_rate * 100.0
                    );
                }
                println!();
            }
            Err(err) => {
                println!("  [FAIL] koume ({label}): {err:?}");
            }
        }
    }

    // 2. Kibinago vertical & horizontal: test native symbolic dynamic axes AND concretized buckets
    for (tag, filename, vertical) in [
        ("kib_v", "kibinago_v_int8.onnx", true),
        ("kib_h", "kibinago_h_int8.onnx", false),
    ] {
        let model_path = models_dir.join(filename);
        println!("\n  --- {tag} ({filename}) ---");

        // 2a. Native symbolic dynamic axes (keepkeep existing `batch` and  and `length` symbols)
        let sym_start = Instant::now();
        let sym_res = (|| -> TractResult<_> {
            let model = tract_onnx::onnx().model_for_path(&model_path)?;
            model.into_optimized()?.into_runnable()
        })();
        match sym_res {
            Ok(runnable) => {
                let opt_ms = sym_start.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "  [PASS] {tag} symbolic (native batch, length) into_optimized+into_runnable: {opt_ms:.1}ms"
                );
                for &frames in &TEST_FRAMES {
                    let len = frames * FRAME_WIDTH;
                    let expected_steps = kibinago_output_steps(len);
                    let x_vec = ref_dir
                        .and_then(|d| read_f32_bin(&d.join(format!("{tag}_f{frames}_x.f32"))).ok())
                        .unwrap_or_else(|| vec![0.0_f32; SHORT_SIDE * len]);
                    let ref_logits = ref_dir.and_then(|d| {
                        read_f32_bin(&d.join(format!("{tag}_f{frames}_logits_pyort.f32"))).ok()
                    });
                    let shape4 = if vertical {
                        (1, 1, len, SHORT_SIDE)
                    } else {
                        (1, 1, SHORT_SIDE, len)
                    };
                    let tensor = tract_ndarray::Array4::from_shape_vec(shape4, x_vec)
                        .expect("valid kibinago input")
                        .into_tensor();
                    match runnable.run(tvec!(tensor.clone().into())) {
                        Ok(_) => {
                            let mut times = Vec::new();
                            let mut out_shape = Vec::new();
                            let mut out_data = Vec::new();
                            for _ in 0..5 {
                                let r0 = Instant::now();
                                let out = runnable.run(tvec!(tensor.clone().into())).unwrap();
                                times.push(r0.elapsed().as_secs_f64() * 1000.0);
                                let v = out[0].to_plain_array_view::<f32>().unwrap();
                                out_shape = v.shape().to_vec();
                                out_data = v.iter().copied().collect();
                            }
                            assert_eq!(out_shape, vec![1, expected_steps, VOCAB_SIZE]);
                            let dec = ctc_greedy_decode(&out_data, frames, vocab);
                            print!(
                                "    symbolic frames={frames:2}: shape={out_shape:?}, infer_median={:.2}ms, dec={dec:?}",
                                median_ms(times)
                            );
                            if let Some(rl) = &ref_logits {
                                let diff = max_abs_diff(&out_data, rl).unwrap_or(f32::NAN);
                                let rate = argmax_match_rate(&out_data, rl, frames, VOCAB_SIZE)
                                    .unwrap_or(0.0);
                                print!(
                                    ", max_abs_diff={diff:.4}, argmax_match={:.1}%",
                                    rate * 100.0
                                );
                            }
                            println!();
                        }
                        Err(e) => {
                            println!("    [FAIL] symbolic frames={frames:2} run error: {e:?}");
                        }
                    }
                }
            }
            Err(e) => {
                println!("  [FAIL] {tag} symbolic (native batch, length) optimize failed: {e:?}");
            }
        }

        // 2b. Concrete static shape per frames bucket using `TypedModel::set_symbols` (batch=1)
        let decluttered = tract_onnx::onnx()
            .model_for_path(&model_path)
            .and_then(|m| m.into_typed())
            .and_then(|t| t.into_decluttered());
        let base_typed = match decluttered {
            Ok(m) => m,
            Err(e) => {
                println!("  [FAIL] {tag} into_typed/declutter failed: {e:?}");
                continue;
            }
        };

        for &frames in &TEST_FRAMES {
            let len = frames * FRAME_WIDTH;
            let expected_steps = kibinago_output_steps(len);
            let x_vec = ref_dir
                .and_then(|d| read_f32_bin(&d.join(format!("{tag}_f{frames}_x.f32"))).ok())
                .unwrap_or_else(|| vec![0.0_f32; SHORT_SIDE * len]);
            let ref_logits = ref_dir.and_then(|d| {
                read_f32_bin(&d.join(format!("{tag}_f{frames}_logits_pyort.f32"))).ok()
            });

            let res = (|| -> TractResult<(Vec<usize>, Vec<f32>, f64, f64)> {
                let mut subs: HashMap<Symbol, TDim> = HashMap::new();
                if let Some(sym) = base_typed.symbols.get("batch") {
                    subs.insert(sym, 1.to_dim());
                }
                if let Some(sym) = base_typed.symbols.get("length") {
                    subs.insert(sym, (len as i64).to_dim());
                }
                let opt0 = Instant::now();
                let runnable = base_typed
                    .set_symbols(&subs)?
                    .into_optimized()?
                    .into_runnable()?;
                let opt_ms = opt0.elapsed().as_secs_f64() * 1000.0;

                let shape4 = if vertical {
                    (1, 1, len, SHORT_SIDE)
                } else {
                    (1, 1, SHORT_SIDE, len)
                };
                let tensor = tract_ndarray::Array4::from_shape_vec(shape4, x_vec)
                    .expect("valid kibinago input")
                    .into_tensor();
                let _ = runnable.run(tvec!(tensor.clone().into()))?;
                let mut times = Vec::new();
                let mut out_shape = Vec::new();
                let mut out_data = Vec::new();
                for _ in 0..5 {
                    let r0 = Instant::now();
                    let out = runnable.run(tvec!(tensor.clone().into()))?;
                    times.push(r0.elapsed().as_secs_f64() * 1000.0);
                    let v = out[0].to_plain_array_view::<f32>()?;
                    out_shape = v.shape().to_vec();
                    out_data = v.iter().copied().collect();
                }
                Ok((out_shape, out_data, opt_ms, median_ms(times)))
            })();

            match res {
                Ok((shape, data, opt_ms, med_ms)) => {
                    assert_eq!(shape, vec![1, expected_steps, VOCAB_SIZE]);
                    let dec = ctc_greedy_decode(&data, frames, vocab);
                    print!(
                        "  [PASS] {tag} concrete frames={frames:2}: shape={shape:?}, opt={opt_ms:.1}ms, infer_median={med_ms:.2}ms, dec={dec:?}"
                    );
                    if let Some(rl) = &ref_logits {
                        let diff = max_abs_diff(&data, rl).unwrap_or(f32::NAN);
                        let rate = argmax_match_rate(&data, rl, frames, VOCAB_SIZE).unwrap_or(0.0);
                        print!(
                            ", max_abs_diff={diff:.4}, argmax_match={:.1}%",
                            rate * 100.0
                        );
                    }
                    println!();
                }
                Err(e) => {
                    println!("  [FAIL] {tag} concrete frames={frames:2}: {e:?}");
                }
            }
        }
    }
}

#[cfg(feature = "ort")]
fn run_ort_spike(models_dir: &Path, ref_dir: Option<&Path>, vocab: &[String]) {
    use ort::session::Session;
    use ort::value::Tensor;

    println!("\n=== [ort] Phase 0 Spike ===");
    let env_res = match env::var("ORT_DYLIB_PATH") {
        Ok(dylib) if !dylib.is_empty() => ort::init_from(dylib)
            .map_err(|e| format!("{e:?}"))
            .and_then(|b| b.build().map_err(|e| format!("{e:?}"))),
        _ => ort::init().build().map_err(|e| format!("{e:?}")),
    };
    let ort_env = match env_res {
        Ok(e) => e,
        Err(e) => {
            println!("  [FAIL] ort::init failed (set ORT_DYLIB_PATH for load-dynamic): {e}");
            return;
        }
    };

    let koume_path = models_dir.join("koume_int8_light.onnx");
    let koume_x: Vec<f32> = ref_dir
        .and_then(|d| read_f32_bin(&d.join("koume_x.f32")).ok())
        .unwrap_or_else(|| vec![0.0_f32; 3 * KOUME_SIZE * KOUME_SIZE]);
    let koume_valid = vec![true; KOUME_SIZE * KOUME_SIZE];
    let koume_ref = ref_dir.and_then(|d| read_f32_bin(&d.join("koume_text_logits_pyort.f32")).ok());

    for threads in [1usize, 4usize] {
        let t0 = Instant::now();
        let res = (|| -> ort::Result<(Vec<usize>, Vec<f32>, f64, f64)> {
            let mut session = Session::builder(&ort_env)?
                .with_intra_threads(threads)?
                .with_inter_threads(1)?
                .commit_from_file(&koume_path)?;
            let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

            let x_val = Tensor::from_array(([1usize, 3, KOUME_SIZE, KOUME_SIZE], koume_x.clone()))?;
            let valid_val =
                Tensor::from_array(([1usize, KOUME_SIZE, KOUME_SIZE], koume_valid.clone()))?;

            {
                let _ = session.run(ort::inputs!["x" => &x_val, "valid" => &valid_val])?;
            }
            let mut times = Vec::new();
            let mut last_shape = Vec::new();
            let mut last_data = Vec::new();
            for _ in 0..5 {
                let r0 = Instant::now();
                let outputs = session.run(ort::inputs!["x" => &x_val, "valid" => &valid_val])?;
                times.push(r0.elapsed().as_secs_f64() * 1000.0);
                let (shape, slice) = outputs["text_logits"].try_extract_tensor::<f32>()?;
                last_shape = shape.iter().map(|&d| d as usize).collect();
                last_data = slice.to_vec();
            }
            Ok((last_shape, last_data, load_ms, median_ms(times)))
        })();

        match res {
            Ok((shape, data, load_ms, med_ms)) => {
                print!(
                    "  [PASS] ort(t={threads}) koume: shape={shape:?}, load={load_ms:.1}ms, infer_median={med_ms:.1}ms"
                );
                if let Some(ref_tl) = &koume_ref {
                    let diff = max_abs_diff(&data, ref_tl).unwrap_or(f32::NAN);
                    let mask_rate = binary_mask_match_rate(&data, ref_tl);
                    print!(
                        ", max_abs_diff={diff:.6}, mask_match={:.4}%",
                        mask_rate * 100.0
                    );
                }
                println!();
            }
            Err(e) => println!("  [FAIL] ort(t={threads}) koume: {e:?}"),
        }
    }

    for (tag, filename, vertical) in [
        ("kib_v", "kibinago_v_int8.onnx", true),
        ("kib_h", "kibinago_h_int8.onnx", false),
    ] {
        let model_path = models_dir.join(filename);
        let t0 = Instant::now();
        let mut session = match (|| -> ort::Result<Session> {
            Session::builder(&ort_env)?
                .with_intra_threads(1)?
                .with_inter_threads(1)?
                .commit_from_file(&model_path)
        })() {
            Ok(s) => s,
            Err(e) => {
                println!("  [FAIL] ort {tag} load: {e:?}");
                continue;
            }
        };
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("  [PASS] ort {tag} loaded in {load_ms:.1}ms");

        for &frames in &TEST_FRAMES {
            let len = frames * FRAME_WIDTH;
            let expected_steps = kibinago_output_steps(len);
            let x_vec = ref_dir
                .and_then(|d| read_f32_bin(&d.join(format!("{tag}_f{frames}_x.f32"))).ok())
                .unwrap_or_else(|| vec![0.0_f32; SHORT_SIDE * len]);
            let ref_logits = ref_dir.and_then(|d| {
                read_f32_bin(&d.join(format!("{tag}_f{frames}_logits_pyort.f32"))).ok()
            });
            let shape = if vertical {
                [1usize, 1, len, SHORT_SIDE]
            } else {
                [1usize, 1, SHORT_SIDE, len]
            };
            let x_val = Tensor::from_array((shape, x_vec)).expect("valid tensor");
            let _ = session.run(ort::inputs!["x" => &x_val]).expect("warmup");
            let mut times = Vec::new();
            let mut out_shape = Vec::new();
            let mut out_data = Vec::new();
            for _ in 0..5 {
                let r0 = Instant::now();
                let outputs = session.run(ort::inputs!["x" => &x_val]).expect("run");
                times.push(r0.elapsed().as_secs_f64() * 1000.0);
                let (s, sl) = outputs["logits"].try_extract_tensor::<f32>().expect("f32");
                out_shape = s.iter().map(|&d| d as usize).collect();
                out_data = sl.to_vec();
            }
            assert_eq!(out_shape, vec![1, expected_steps, VOCAB_SIZE]);
            let dec = ctc_greedy_decode(&out_data, frames, vocab);
            print!(
                "    ort {tag} frames={frames:2}: shape={out_shape:?}, infer_median={:.2}ms, dec={dec:?}",
                median_ms(times)
            );
            if let Some(rl) = &ref_logits {
                let diff = max_abs_diff(&out_data, rl).unwrap_or(f32::NAN);
                let rate = argmax_match_rate(&out_data, rl, frames, VOCAB_SIZE).unwrap_or(0.0);
                print!(
                    ", max_abs_diff={diff:.6}, argmax_match={:.1}%",
                    rate * 100.0
                );
            }
            println!();
        }
    }
}

fn main() {
    let models_dir = env::var("ORONO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"));
    #[cfg(any(feature = "tract", feature = "ort"))]
    let ref_dir = env::var("ORONO_SPIKE_REF_DIR").ok().map(PathBuf::from);

    if !models_dir.exists() {
        eprintln!(
            "Models directory not found: {} (set ORONO_MODELS_DIR)",
            models_dir.display()
        );
        std::process::exit(1);
    }

    let vocab = load_vocab(&models_dir.join("vocab.json")).expect("failed to load vocab.json");
    println!(
        "Loaded vocab.json: {} entries (blank={:?})",
        vocab.len(),
        vocab.first()
    );
    assert_eq!(vocab.len(), VOCAB_SIZE);

    #[cfg(feature = "tract")]
    run_tract_spike(&models_dir, ref_dir.as_deref(), &vocab);

    #[cfg(feature = "ort")]
    run_ort_spike(&models_dir, ref_dir.as_deref(), &vocab);

    #[cfg(not(any(feature = "tract", feature = "ort")))]
    println!("No runtime feature enabled; enable `--features tract` and/or `--features ort`.");
}
