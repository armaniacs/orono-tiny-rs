//! Evaluation & benchmark harness CLI for `orono-tiny` (PBI-008).
//!
//! Live benchmark mode (always run with `--release`!):
//!   cargo run --release --example eval_bench -- \
//!     --dataset-dir eval-local/synthetic \
//!     --models-dir orono-tiny-models \
//!     --runtime tract \
//!     --warmup 1 --runs 3 \
//!     --output-json eval-local/report.json \
//!     --output-md eval-local/report.md
//!
//! Offline comparison mode (no ONNX models required):
//!   cargo run --release --example eval_bench -- \
//!     --dataset-dir eval-local/synthetic \
//!     --predictions-json eval-local/predictions.json \
//!     --baseline-json eval-local/ppocrv6_baseline.json

mod metrics;

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use orono_tiny::{Orientation, OronoConfig, OronoOcr, RuntimeKind, TextLine};
use sha2::{Digest, Sha256};

use crate::metrics::{
    build_report, character_error_rate, load_baseline_json, median, render_report_json,
    render_report_markdown, resolve_ground_truth_path, run_offline_evaluation, EnvironmentMetadata,
    Normalization, OfflineEvalConfig, PageEvalRecord,
};

struct CliArgs {
    dataset_dir: PathBuf,
    models_dir: Option<PathBuf>,
    predictions_json: Option<PathBuf>,
    baseline_json: Option<PathBuf>,
    output_json: Option<PathBuf>,
    output_md: Option<PathBuf>,
    runtime: RuntimeKind,
    intra_threads: Option<usize>,
    plan_cache_capacity: Option<usize>,
    detector_threads: Option<usize>,
    exclude_ruby_lines: bool,
    exact_frame_width: bool,
    det_score_threshold: Option<f32>,
    det_min_area: Option<usize>,
    warmup: usize,
    runs: usize,
    redact_text: bool,
    require_ground_truth: bool,
    normalization: Normalization,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = env::args().skip(1);
    let mut dataset_dir: Option<PathBuf> = None;
    let mut models_dir: Option<PathBuf> = None;
    let mut predictions_json: Option<PathBuf> = None;
    let mut baseline_json: Option<PathBuf> = None;
    let mut output_json: Option<PathBuf> = None;
    let mut output_md: Option<PathBuf> = None;
    let mut runtime = RuntimeKind::default();
    let mut intra_threads: Option<usize> = None;
    let mut plan_cache_capacity: Option<usize> = None;
    let mut detector_threads: Option<usize> = None;
    let mut exclude_ruby_lines = false;
    let mut exact_frame_width = false;
    let mut det_score_threshold: Option<f32> = None;
    let mut det_min_area: Option<usize> = None;
    let mut warmup = 1usize;
    let mut runs = 1usize;
    let mut redact_text = true;
    let mut require_ground_truth = false;
    let mut normalization = Normalization::IgnoreWhitespace;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dataset-dir" => dataset_dir = Some(PathBuf::from(next_val(&mut args, &arg)?)),
            "--models-dir" => models_dir = Some(PathBuf::from(next_val(&mut args, &arg)?)),
            "--predictions-json" => {
                predictions_json = Some(PathBuf::from(next_val(&mut args, &arg)?));
            }
            "--baseline-json" => baseline_json = Some(PathBuf::from(next_val(&mut args, &arg)?)),
            "--output-json" => output_json = Some(PathBuf::from(next_val(&mut args, &arg)?)),
            "--output-md" => output_md = Some(PathBuf::from(next_val(&mut args, &arg)?)),
            "--runtime" => {
                let v = next_val(&mut args, &arg)?;
                runtime = match v.as_str() {
                    "tract" => RuntimeKind::Tract,
                    "ort" => RuntimeKind::Ort,
                    other => {
                        return Err(format!("unsupported --runtime `{other}` (use tract|ort)"))
                    }
                };
            }
            "--threads" => {
                let v = next_val(&mut args, &arg)?;
                intra_threads = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid --threads `{v}`"))?,
                );
            }
            "--plan-cache-capacity" => {
                let v = next_val(&mut args, &arg)?;
                plan_cache_capacity = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid --plan-cache-capacity `{v}`"))?,
                );
            }
            "--detector-threads" => {
                let v = next_val(&mut args, &arg)?;
                detector_threads = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid --detector-threads `{v}`"))?,
                );
            }
            "--det-score-threshold" => {
                let v = next_val(&mut args, &arg)?;
                det_score_threshold = Some(
                    v.parse::<f32>()
                        .map_err(|_| format!("invalid --det-score-threshold `{v}`"))?,
                );
            }
            "--det-min-area" => {
                let v = next_val(&mut args, &arg)?;
                det_min_area = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid --det-min-area `{v}`"))?,
                );
            }
            "--warmup" => {
                let v = next_val(&mut args, &arg)?;
                warmup = v
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --warmup `{v}`"))?;
            }
            "--runs" => {
                let v = next_val(&mut args, &arg)?;
                runs = v
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --runs `{v}`"))?
                    .max(1);
            }
            "--redact-text" => redact_text = true,
            "--include-text" => redact_text = false,
            "--exclude-ruby" => exclude_ruby_lines = true,
            "--exact-frame-width" => exact_frame_width = true,
            "--require-ground-truth" => require_ground_truth = true,
            "--exact-whitespace" => normalization = Normalization::None,
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument `{other}` (pass --help)")),
        }
    }

    let dataset_dir = dataset_dir.ok_or_else(|| "--dataset-dir is required".to_string())?;
    Ok(CliArgs {
        dataset_dir,
        models_dir,
        predictions_json,
        baseline_json,
        output_json,
        output_md,
        runtime,
        intra_threads,
        plan_cache_capacity,
        detector_threads,
        exclude_ruby_lines,
        exact_frame_width,
        det_score_threshold,
        det_min_area,
        warmup,
        runs,
        redact_text,
        require_ground_truth,
        normalization,
    })
}

fn next_val(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn print_usage() {
    println!(
        "eval_bench: Orono Tiny evaluation & PP-OCRv6 comparison harness\n\
         \n\
         Options:\n\
           --dataset-dir <DIR>       Directory with <category>/<id>.png (+ optional .txt GT)\n\
           --models-dir <DIR>        Model directory (live OCR mode; default: ORONO_MODELS_DIR)\n\
           --predictions-json <FILE> Offline predictions JSON (skips live OCR)\n\
           --baseline-json <FILE>    Baseline summary JSON (e.g. PP-OCRv6) for Pass/Fail table\n\
           --runtime tract|ort       Inference runtime (default: crate default)\n\
           --threads <N>             Intra-op thread count\n\
           --plan-cache-capacity <N> tract fixed-shape plan cache size (0: shape-generic plan only)\n\
           --detector-threads <N>   Detector thread count (tract only; default: auto 1..=4)\n\
           --det-score-threshold <F> Detection score threshold (default: crate default)\n\
           --det-min-area <N>        Minimum detected region area in pixels (default: crate default)\n\
           --warmup <N>              Warmup runs (default: 1)\n\
           --runs <N>                Timed runs per page (median reported, default: 1)\n\
           --redact-text             Omit raw page text from reports (DEFAULT)\n\
           --include-text            Include raw text in JSON output (only for non-sensitive data)\n\
           --exclude-ruby            Exclude ruby (furigana) lines by geometry (default: off)\n\
           --exact-frame-width       Run the recognizer at each line's exact frame width (default: off)\n\
           --require-ground-truth    Fail if any evaluated page lacks a .txt ground truth\n\
           --exact-whitespace        Do not strip whitespace/newlines before CER\n\
           --output-json <FILE>      Write JSON report\n\
           --output-md <FILE>        Write Markdown report"
    );
}

fn sha256_file_hex(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Some(hex)
}

fn collect_dataset_images(root: &Path) -> Result<Vec<(String, String, PathBuf)>, String> {
    let mut found = Vec::new();
    let entries = fs::read_dir(root)
        .map_err(|e| format!("failed to read dataset dir {}: {e}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            let category = entry.file_name().to_string_lossy().into_owned();
            let sub_entries = fs::read_dir(&path)
                .map_err(|e| format!("failed to read category dir {}: {e}", path.display()))?;
            for sub in sub_entries {
                let sub = sub.map_err(|e| format!("dir entry error: {e}"))?;
                let sub_path = sub.path();
                if is_supported_image(&sub_path) {
                    let page_id = sub_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "unknown".to_string());
                    found.push((category.clone(), page_id, sub_path));
                }
            }
        } else if is_supported_image(&path) {
            let page_id = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "unknown".to_string());
            found.push(("default".to_string(), page_id, path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(found)
}

fn is_supported_image(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
}

/// Evaluation-only reading-order helper so page-level CER compares consistently against GT.
///
/// This is a **provisional, eval-bench-only implementation** of reading order. It is
/// intentionally NOT part of `orono-tiny` core: reading-order sequencing (XY-Cut / Koruri)
/// is delegated to the caller (e.g. `pdfukei`). Do not promote this function to the core crate.
///
/// Sorts horizontal lines top-to-bottom (then left-to-right) before vertical lines grouped into
/// top-to-bottom tiers (by top-edge y relative to the uppermost vertical line) and sorted
/// right-to-left within each tier. Reading order is intentionally outside `orono-tiny` core.
fn join_lines_for_eval(lines: &[TextLine]) -> String {
    let center = |line: &TextLine| -> (f32, f32) {
        let cx = line.quad.iter().map(|p| p[0]).sum::<f32>() * 0.25;
        let cy = line.quad.iter().map(|p| p[1]).sum::<f32>() * 0.25;
        (cx, cy)
    };
    let top_y =
        |line: &TextLine| -> f32 { line.quad.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min) };

    let mut horiz: Vec<&TextLine> = lines
        .iter()
        .filter(|l| l.orientation == Orientation::Horizontal)
        .collect();
    horiz.sort_by(|a, b| {
        let (ax, ay) = center(a);
        let (bx, by) = center(b);
        ay.total_cmp(&by).then_with(|| ax.total_cmp(&bx))
    });

    let mut vert: Vec<&TextLine> = lines
        .iter()
        .filter(|l| l.orientation == Orientation::Vertical)
        .collect();
    let min_top = vert.iter().map(|l| top_y(l)).fold(f32::INFINITY, f32::min);
    vert.sort_by(|a, b| {
        let (ax, ay) = center(a);
        let (bx, by) = center(b);
        let a_band = ((top_y(a) - min_top) / 450.0).floor() as i32;
        let b_band = ((top_y(b) - min_top) / 450.0).floor() as i32;
        a_band
            .cmp(&b_band)
            .then_with(|| bx.total_cmp(&ax))
            .then_with(|| ay.total_cmp(&by))
    });

    let mut out = Vec::with_capacity(lines.len());
    for l in horiz.into_iter().chain(vert) {
        out.push(l.text.as_str());
    }
    out.join("\n")
}

fn enabled_features_label() -> String {
    let mut feats = Vec::new();
    if cfg!(feature = "tract") {
        feats.push("tract");
    }
    if cfg!(feature = "ort") {
        feats.push("ort");
    }
    if cfg!(feature = "download") {
        feats.push("download");
    }
    if feats.is_empty() {
        "none".to_string()
    } else {
        feats.join(",")
    }
}

fn main() {
    if cfg!(debug_assertions) {
        eprintln!(
            "[WARNING] eval_bench is running in DEBUG mode! Latency numbers will be 10x+ slower.\n\
             [WARNING] Always run benchmarks with `cargo run --release --example eval_bench`."
        );
    }

    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    let baseline = match &cli.baseline_json {
        Some(path) => match load_baseline_json(path) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        },
        None => None,
    };

    let report = if let Some(preds_path) = cli.predictions_json {
        let cfg = OfflineEvalConfig {
            dataset_dir: cli.dataset_dir,
            predictions_json: preds_path,
            baseline,
            normalization: cli.normalization,
            redact_text: cli.redact_text,
            require_ground_truth: cli.require_ground_truth,
        };
        match run_offline_evaluation(&cfg) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    } else {
        let models_dir = cli
            .models_dir
            .or_else(|| env::var("ORONO_MODELS_DIR").ok().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("orono-tiny-models"));

        let images = match collect_dataset_images(&cli.dataset_dir) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                eprintln!(
                    "error: no PNG/JPEG images found in {}",
                    cli.dataset_dir.display()
                );
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        };

        let mut model_sha256 = BTreeMap::new();
        for fname in [
            "koume_int8_light.onnx",
            "kibinago_v_int8.onnx",
            "kibinago_h_int8.onnx",
            "vocab.json",
        ] {
            if let Some(h) = sha256_file_hex(&models_dir.join(fname)) {
                model_sha256.insert(fname.to_string(), h);
            }
        }

        let mut cfg = OronoConfig::default()
            .with_runtime(cli.runtime)
            .with_intra_threads(cli.intra_threads)
            .with_plan_cache_capacity(cli.plan_cache_capacity)
            .with_detector_threads(cli.detector_threads)
            .with_exclude_ruby_lines(cli.exclude_ruby_lines)
            .with_exact_frame_width(cli.exact_frame_width);
        if let Some(t) = cli.det_score_threshold {
            cfg = cfg.with_det_score_threshold(t);
        }
        if let Some(a) = cli.det_min_area {
            cfg = cfg.with_det_min_area(a);
        }

        let load_start = Instant::now();
        let mut engine = match OronoOcr::from_dir(&models_dir, cfg) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("error initializing OronoOcr: {e}");
                std::process::exit(1);
            }
        };
        let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;

        for _ in 0..cli.warmup {
            if let Err(e) = engine.warmup() {
                eprintln!("error during warmup: {e}");
                std::process::exit(1);
            }
        }

        let mut records = Vec::with_capacity(images.len());
        for (category, page_id, img_path) in images {
            let img = match image::open(&img_path) {
                Ok(i) => i,
                Err(e) => {
                    eprintln!("error opening {}: {e}", img_path.display());
                    std::process::exit(1);
                }
            };

            let mut det_samples = Vec::with_capacity(cli.runs);
            let mut rec_samples = Vec::with_capacity(cli.runs);
            let mut tot_samples = Vec::with_capacity(cli.runs);
            let mut last_lines = Vec::new();

            for _ in 0..cli.runs {
                let t0 = Instant::now();
                let detected = match engine.detect(&img) {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("detect error on {page_id}: {e}");
                        std::process::exit(1);
                    }
                };
                let d_ms = t0.elapsed().as_secs_f64() * 1000.0;

                let t1 = Instant::now();
                let recognized = match engine.recognize_detected(&img, &detected) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("recognize error on {page_id}: {e}");
                        std::process::exit(1);
                    }
                };
                let r_ms = t1.elapsed().as_secs_f64() * 1000.0;

                det_samples.push(d_ms);
                rec_samples.push(r_ms);
                tot_samples.push(d_ms + r_ms);
                last_lines = recognized;
            }

            let vertical_lines = last_lines
                .iter()
                .filter(|l| l.orientation == Orientation::Vertical)
                .count();
            let horizontal_lines = last_lines
                .iter()
                .filter(|l| l.orientation == Orientation::Horizontal)
                .count();
            let predicted = join_lines_for_eval(&last_lines);

            let gt_path = resolve_ground_truth_path(&cli.dataset_dir, &category, &page_id);
            let gt_text = if gt_path.exists() {
                match fs::read_to_string(&gt_path) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        eprintln!("error reading GT {}: {e}", gt_path.display());
                        std::process::exit(1);
                    }
                }
            } else if cli.require_ground_truth {
                eprintln!(
                    "error: missing ground truth file for page `{page_id}` (expected {})",
                    gt_path.display()
                );
                std::process::exit(1);
            } else {
                None
            };

            let cer = gt_text
                .as_deref()
                .map(|gt| character_error_rate(gt, &predicted, cli.normalization));

            records.push(PageEvalRecord {
                page_id,
                category,
                detect_ms: median(&det_samples).unwrap_or(0.0),
                recognize_ms: median(&rec_samples).unwrap_or(0.0),
                total_ms: median(&tot_samples).unwrap_or(0.0),
                line_count: last_lines.len(),
                vertical_lines,
                horizontal_lines,
                cer,
                reference_text: if cli.redact_text { None } else { gt_text },
                predicted_text: if cli.redact_text {
                    None
                } else {
                    Some(predicted)
                },
            });
        }

        let env_meta = EnvironmentMetadata {
            os: env::consts::OS.to_string(),
            arch: env::consts::ARCH.to_string(),
            runtime: format!("{:?}", cli.runtime),
            features: enabled_features_label(),
            intra_threads: cli.intra_threads,
            release_build: !cfg!(debug_assertions),
            model_sha256,
        };

        build_report(
            env_meta,
            Some(load_ms),
            cli.redact_text,
            records,
            baseline.as_ref(),
        )
    };

    let md = render_report_markdown(&report);
    let json_str = render_report_json(&report);

    if let Some(json_path) = cli.output_json {
        if let Some(parent) = json_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&json_path, &json_str).expect("write JSON report");
    }
    if let Some(md_path) = cli.output_md {
        if let Some(parent) = md_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&md_path, &md).expect("write Markdown report");
    }

    println!("{md}");
}
