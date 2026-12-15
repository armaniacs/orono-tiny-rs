//! Per-op timing harness for tract plans (test-only).
//!
//! Hotspot candidates for the detector and recognizer come from this breakdown,
//! not from guesses. Numbers depend on host load: confirm any conclusion with an
//! interleaved A/B (`scripts/bench_ab.py`) before acting on it.
//!
//! ```text
//! ORONO_MODELS_DIR=orono-tiny-models cargo test --release --lib \
//!   backend::tract::profile -- --ignored --nocapture
//! ```
//!
//! `ORONO_PROFILE_THREADS` overrides the detector pool size (default 4).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tract_onnx::prelude::*;
use tract_onnx::tract_core::plan::{eval, SimpleState};

use super::{concretize, detector_executor, load_detector_with, load_recognizer, SharedPlan};
use crate::backend::{KIBINAGO_FRAME_WIDTH, KIBINAGO_SHORT_SIDE, KOUME_INPUT_SIZE};
use crate::loader::ModelBundle;

/// Averaged per-run timings of one plan.
#[derive(Debug, Default)]
pub(super) struct OpProfile {
    /// op name -> (mean time per run, node count)
    pub by_op: BTreeMap<String, (Duration, usize)>,
    /// (op name, node name) -> mean time per run
    pub by_node: BTreeMap<(String, String), Duration>,
    /// Mean wall time per run, including input/output handling.
    pub wall: Duration,
}

/// Runs `plan` `runs` times and averages per-node time over the runs after the
/// first, which is discarded as warmup.
pub(super) fn profile_plan(
    plan: &SharedPlan,
    inputs: &TVec<TValue>,
    runs: usize,
) -> TractResult<OpProfile> {
    if runs < 2 {
        return Err(TractError::msg(
            "profile needs at least 2 runs (1 warmup + 1 measured)",
        ));
    }
    let measured = (runs - 1) as u32;
    let mut op_totals: BTreeMap<String, (Duration, usize)> = BTreeMap::new();
    let mut node_totals: BTreeMap<(String, String), Duration> = BTreeMap::new();
    let mut wall = Duration::ZERO;
    for run in 0..runs {
        let mut state = SimpleState::new(plan)?;
        let mut timings: Vec<(String, String, Duration)> = Vec::new();
        let start = Instant::now();
        state.run_plan_with_eval(inputs.clone(), |ctx, op_state, node, node_inputs| {
            let t = Instant::now();
            let out = eval(ctx, op_state, node, node_inputs);
            timings.push((node.op().name().to_string(), node.name.clone(), t.elapsed()));
            out
        })?;
        if run == 0 {
            continue;
        }
        wall += start.elapsed();
        let mut ops_this_run: BTreeMap<String, (Duration, usize)> = BTreeMap::new();
        for (op, name, d) in timings {
            let entry = ops_this_run.entry(op.clone()).or_default();
            entry.0 += d;
            entry.1 += 1;
            *node_totals.entry((op, name)).or_default() += d;
        }
        for (op, (d, count)) in ops_this_run {
            let entry = op_totals.entry(op).or_default();
            entry.0 += d;
            entry.1 = count;
        }
    }
    Ok(OpProfile {
        by_op: op_totals
            .into_iter()
            .map(|(k, (d, c))| (k, (d / measured, c)))
            .collect(),
        by_node: node_totals
            .into_iter()
            .map(|(k, d)| (k, d / measured))
            .collect(),
        wall: wall / measured,
    })
}

/// Renders the breakdown as Markdown tables ready to paste into `docs/eval/`.
pub(super) fn render(title: &str, profile: &OpProfile, top_ops: usize, top_nodes: usize) -> String {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let mut out = String::new();
    let _ = writeln!(out, "### {title}（wall {:.1} ms）\n", ms(profile.wall));
    let _ = writeln!(out, "| 演算 | 時間 (ms) | ノード数 |\n|---|---:|---:|");
    let mut ops: Vec<_> = profile.by_op.iter().collect();
    ops.sort_by_key(|entry| std::cmp::Reverse(entry.1 .0));
    for (op, (d, count)) in ops.into_iter().take(top_ops) {
        let _ = writeln!(out, "| `{op}` | {:.2} | {count} |", ms(*d));
    }
    let _ = writeln!(out, "\n| ノード | 演算 | 時間 (ms) |\n|---|---|---:|");
    let mut nodes: Vec<_> = profile.by_node.iter().collect();
    nodes.sort_by_key(|entry| std::cmp::Reverse(*entry.1));
    for ((op, name), d) in nodes.into_iter().take(top_nodes) {
        let _ = writeln!(out, "| `{name}` | `{op}` | {:.2} |", ms(*d));
    }
    out
}

/// Deterministic pseudo-random values in `[-1, 1)`, so profiles need no real page.
fn pseudo_random(len: usize, seed: u64) -> Vec<f32> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        })
        .collect()
}

fn detector_inputs() -> TractResult<TVec<TValue>> {
    let size = KOUME_INPUT_SIZE;
    let x = pseudo_random(3 * size * size, 7);
    Ok(tvec!(
        Tensor::from_shape(&[1, 3, size, size], &x)?.into(),
        Tensor::from_shape(&[1, size, size], &vec![true; size * size])?.into()
    ))
}

fn recognizer_inputs(vertical: bool, batch: usize, frames: usize) -> TractResult<TVec<TValue>> {
    let length = frames * KIBINAGO_FRAME_WIDTH;
    let shape = if vertical {
        [batch, 1, length, KIBINAGO_SHORT_SIDE]
    } else {
        [batch, 1, KIBINAGO_SHORT_SIDE, length]
    };
    // Crops are non-negative (white = 0.0 padding), so use magnitudes.
    let x: Vec<f32> = pseudo_random(batch * length * KIBINAGO_SHORT_SIDE, 11)
        .into_iter()
        .map(f32::abs)
        .collect();
    Ok(tvec!(Tensor::from_shape(&shape, &x)?.into()))
}

fn models_bundle() -> ModelBundle<'static> {
    let dir = std::env::var("ORONO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"));
    assert!(
        dir.exists(),
        "models directory not found: {} (set ORONO_MODELS_DIR)",
        dir.display()
    );
    ModelBundle::from_dir(&dir, true).expect("verified bundle must load")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tract_onnx::tract_core::ops::math;

    /// Source -> Add(source, source) -> Mul(add, add): two nodes of two ops.
    fn tiny_plan() -> SharedPlan {
        let mut model = TypedModel::default();
        let source = model.add_source("x", f32::fact([4, 8])).unwrap();
        let sum = model
            .wire_node("add", math::add(), &[source, source])
            .unwrap()[0];
        let product = model.wire_node("mul", math::mul(), &[sum, sum]).unwrap();
        model.select_output_outlets(&product).unwrap();
        model.into_runnable().unwrap()
    }

    fn tiny_inputs() -> TVec<TValue> {
        tvec!(Tensor::from_shape(&[4, 8], &[1.0f32; 32]).unwrap().into())
    }

    #[test]
    fn profile_counts_every_op_and_node() {
        let profile = profile_plan(&tiny_plan(), &tiny_inputs(), 3).unwrap();
        assert_eq!(profile.by_op.get("Add").map(|v| v.1), Some(1));
        assert_eq!(profile.by_op.get("Mul").map(|v| v.1), Some(1));
        let names: Vec<_> = profile
            .by_node
            .keys()
            .map(|(_, name)| name.as_str())
            .collect();
        assert!(
            names.contains(&"add") && names.contains(&"mul"),
            "{names:?}"
        );
    }

    #[test]
    fn node_time_never_exceeds_wall_time() {
        let profile = profile_plan(&tiny_plan(), &tiny_inputs(), 3).unwrap();
        let node_sum: Duration = profile.by_node.values().sum();
        assert!(
            node_sum <= profile.wall,
            "{node_sum:?} > {:?}",
            profile.wall
        );
    }

    #[test]
    fn profile_rejects_runs_without_a_measured_pass() {
        assert!(profile_plan(&tiny_plan(), &tiny_inputs(), 1).is_err());
    }

    #[test]
    fn render_lists_ops_and_nodes_as_markdown() {
        let profile = profile_plan(&tiny_plan(), &tiny_inputs(), 2).unwrap();
        let text = render("tiny", &profile, 5, 5);
        assert!(
            text.contains("| `Add` |") && text.contains("| `mul` |"),
            "{text}"
        );
    }

    #[test]
    fn pseudo_random_inputs_are_deterministic_and_bounded() {
        let a = pseudo_random(64, 3);
        assert_eq!(a, pseudo_random(64, 3));
        assert!(a.iter().all(|v| (-1.0..1.0).contains(v)));
    }

    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn profile_detector_ops() {
        let bundle = models_bundle();
        let threads = std::env::var("ORONO_PROFILE_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4);
        let plan = load_detector_with(&bundle.detector_onnx, detector_executor(threads), true)
            .expect("detector must load");
        let profile = profile_plan(&plan, &detector_inputs().unwrap(), 4).unwrap();
        println!(
            "{}",
            render(&format!("検出器（{threads} スレッド）"), &profile, 18, 12)
        );
    }

    #[test]
    #[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR"]
    fn profile_recognizer_symbolic_vs_concretized() {
        let bundle = models_bundle();
        for (vertical, bytes, tag) in [
            (true, &bundle.recognizer_vertical_onnx, "縦"),
            (false, &bundle.recognizer_horizontal_onnx, "横"),
        ] {
            let base = load_recognizer(bytes, "profile").expect("recognizer must load");
            let symbolic: SharedPlan = base
                .clone()
                .into_optimized()
                .and_then(|m| m.into_runnable())
                .expect("symbolic plan must build");
            for (batch, frames) in [(4usize, 16usize), (4, 40), (1, 32)] {
                let fixed = concretize(&base, batch, frames).expect("fixed plan must build");
                let inputs = recognizer_inputs(vertical, batch, frames).unwrap();
                let sym = profile_plan(&symbolic, &inputs, 6).unwrap();
                let con = profile_plan(&fixed, &inputs, 6).unwrap();
                println!(
                    "{}",
                    render(
                        &format!("{tag} batch {batch} x frames {frames} シンボリック"),
                        &sym,
                        8,
                        5
                    )
                );
                println!(
                    "{}",
                    render(
                        &format!("{tag} batch {batch} x frames {frames} 固定形状"),
                        &con,
                        8,
                        5
                    )
                );
            }
        }
    }
}
