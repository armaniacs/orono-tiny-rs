//! PBI-006 end-to-end tests.
//!
//! The `bdd_*` tests run in CI with synthetic bytes and assert the public
//! error contract (missing files, corrupt models, disabled runtimes).
//!
//! The `e2e_*` tests are `#[ignore]`d: they need the real Orono Tiny models in
//! `ORONO_MODELS_DIR` (defaults to `./orono-tiny-models`, git-ignored) and a
//! rendered fixture page (`ORONO_E2E_PAGE`, `ORONO_E2E_EXPECTED`; defaults point
//! at `/tmp/orono-e2e/`). The page and its line-level transcript can be
//! regenerated locally with PIL:
//!
//! ```sh
//! python3 /tmp/render_page.py  # see PBI-006 notes for the script
//! ORONO_MODELS_DIR=./orono-tiny-models cargo test --release --test e2e_real_models -- --ignored
//! ```

use std::path::PathBuf;

use orono_tiny::{ModelBytes, OronoConfig, OronoError, OronoOcr, PagesOptions, RuntimeKind};

fn synthetic_vocab_json() -> Vec<u8> {
    let mut entries = vec![String::new(), "あ".to_string()];
    entries.extend((2..8708).map(|index| format!("v{index}")));
    serde_json::to_vec(&entries).expect("synthetic vocab must serialize")
}

fn garbage_bundle(vocab_json: &[u8]) -> ModelBytes<'_> {
    ModelBytes {
        detector_onnx: b"not-an-onnx-model",
        recognizer_vertical_onnx: b"not-an-onnx-model",
        recognizer_horizontal_onnx: b"not-an-onnx-model",
        vocab_json,
    }
}

#[test]
fn bdd_missing_model_dir_reports_missing_model_file() {
    let err =
        OronoOcr::from_dir("/nonexistent-orono-models-dir", OronoConfig::default()).unwrap_err();
    assert!(
        matches!(err, OronoError::MissingModelFile(_)),
        "unexpected error: {err:?}"
    );
}

#[cfg(feature = "tract")]
#[test]
fn bdd_corrupt_model_bytes_fail_fast_at_construction() {
    let vocab = synthetic_vocab_json();
    let config = OronoConfig::default().with_verify_sha256(false);
    let err = OronoOcr::from_bytes(garbage_bundle(&vocab), config).unwrap_err();
    assert!(
        matches!(err, OronoError::BackendInit(_)),
        "corrupt ONNX bytes must fail with BackendInit, got: {err:?}"
    );
}

#[cfg(not(feature = "tract"))]
#[test]
fn bdd_default_runtime_is_unsupported_without_tract_feature() {
    let vocab = synthetic_vocab_json();
    let err = OronoOcr::from_bytes(garbage_bundle(&vocab), OronoConfig::default()).unwrap_err();
    assert!(
        matches!(err, OronoError::UnsupportedRuntime(RuntimeKind::Tract)),
        "unexpected error: {err:?}"
    );
}

#[cfg(feature = "ort")]
#[test]
fn bdd_ort_backend_rejects_corrupt_bytes_with_backend_init() {
    let vocab = synthetic_vocab_json();
    let config = OronoConfig::default()
        .with_runtime(RuntimeKind::Ort)
        .with_verify_sha256(false);
    let err = OronoOcr::from_bytes(garbage_bundle(&vocab), config).unwrap_err();
    assert!(
        matches!(err, OronoError::BackendInit(_)),
        "corrupt ONNX bytes must fail with BackendInit, got: {err:?}"
    );
}

#[cfg(not(feature = "ort"))]
#[test]
fn bdd_ort_runtime_is_unsupported_without_ort_feature() {
    let vocab = synthetic_vocab_json();
    let config = OronoConfig::default().with_runtime(RuntimeKind::Ort);
    let err = OronoOcr::from_bytes(garbage_bundle(&vocab), config).unwrap_err();
    assert!(
        matches!(err, OronoError::UnsupportedRuntime(RuntimeKind::Ort)),
        "unexpected error: {err:?}"
    );
}

/// Character error rate between a reference and a hypothesis string.
fn character_error_rate(reference: &str, hypothesis: &str) -> f64 {
    let reference: Vec<char> = reference.chars().collect();
    let hypothesis: Vec<char> = hypothesis.chars().collect();
    if reference.is_empty() {
        return f64::from(!hypothesis.is_empty());
    }
    let mut prev: Vec<usize> = (0..=hypothesis.len()).collect();
    let mut curr = vec![0usize; hypothesis.len() + 1];
    for i in 1..=reference.len() {
        curr[0] = i;
        for j in 1..=hypothesis.len() {
            let cost = usize::from(reference[i - 1] != hypothesis[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[hypothesis.len()] as f64 / reference.len() as f64
}

fn models_dir() -> PathBuf {
    std::env::var("ORONO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"))
}

fn e2e_page() -> Option<(PathBuf, PathBuf)> {
    let page = std::env::var("ORONO_E2E_PAGE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp/orono-e2e/page.png"));
    let expected = std::env::var("ORONO_E2E_EXPECTED")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp/orono-e2e/expected.txt"));
    if page.exists() && expected.exists() {
        Some((page, expected))
    } else {
        None
    }
}

fn load_expected(path: &PathBuf) -> Vec<(orono_tiny::Orientation, String)> {
    use orono_tiny::Orientation;

    let raw = std::fs::read_to_string(path).expect("expected transcript must be readable");
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (tag, text) = line
                .split_once('\t')
                .expect("expected lines are TAG\\tTEXT");
            let orientation = match tag {
                "H" => Orientation::Horizontal,
                "V" => Orientation::Vertical,
                other => panic!("unknown orientation tag: {other}"),
            };
            (orientation, text.to_string())
        })
        .collect()
}

#[test]
#[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR and a fixture page"]
fn e2e_warmup_and_recognize_mixed_page_returns_wellformed_lines() {
    let Some((page_path, _)) = e2e_page() else {
        eprintln!("skipping: fixture page not found (set ORONO_E2E_PAGE)");
        return;
    };
    let dir = models_dir();
    assert!(dir.exists(), "models dir not found: {}", dir.display());

    let mut ocr = OronoOcr::from_dir(&dir, OronoConfig::default()).expect("engine must load");
    ocr.warmup().expect("warmup must succeed");

    let image = image::open(&page_path).expect("fixture page must decode");
    let lines = ocr.recognize(&image).expect("recognize must succeed");
    println!("recognized {} lines:", lines.len());
    for line in &lines {
        println!(
            "  [{:?}] {:?} (det={:.3}, rec={:.3})",
            line.orientation, line.text, line.detection_score, line.recognition_confidence
        );
        assert!((0.0..=1.0).contains(&line.detection_score));
        assert!((0.0..=1.0).contains(&line.recognition_confidence));
        for point in line.quad.iter().chain(line.polygon.iter()) {
            assert!(point[0].is_finite() && point[1].is_finite());
            assert!((0.0..=image.width() as f32).contains(&point[0]));
            assert!((0.0..=image.height() as f32).contains(&point[1]));
        }
    }
    assert!(
        lines
            .iter()
            .any(|line| line.orientation == orono_tiny::Orientation::Horizontal),
        "mixed page must yield at least one horizontal line"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.orientation == orono_tiny::Orientation::Vertical),
        "mixed page must yield at least one vertical line"
    );
}

#[test]
#[ignore = "requires local Orono Tiny ONNX models via ORONO_MODELS_DIR and a fixture page"]
fn e2e_rendered_page_matches_ground_truth_transcript() {
    let Some((page_path, expected_path)) = e2e_page() else {
        eprintln!("skipping: fixture page not found (set ORONO_E2E_PAGE)");
        return;
    };
    let dir = models_dir();
    assert!(dir.exists(), "models dir not found: {}", dir.display());
    let expected = load_expected(&expected_path);
    assert!(!expected.is_empty());

    let mut ocr = OronoOcr::from_dir(&dir, OronoConfig::default()).expect("engine must load");
    ocr.warmup().expect("warmup must succeed");
    let image = image::open(&page_path).expect("fixture page must decode");
    let lines = ocr.recognize(&image).expect("recognize must succeed");

    // Greedy per-expected-line best match restricted to the same orientation.
    let mut total = 0.0;
    for (orientation, text) in &expected {
        let best = lines
            .iter()
            .filter(|line| line.orientation == *orientation)
            .map(|line| character_error_rate(text, &line.text))
            .min_by(|a, b| a.total_cmp(b))
            .unwrap_or(1.0);
        println!("expected [{orientation:?}] {text:?} -> CER {best:.4}");
        total += best;
    }
    let mean_cer = total / expected.len() as f64;
    println!("mean CER vs ground truth: {mean_cer:.4}");
    assert!(
        mean_cer <= 0.10,
        "mean CER vs ground truth must stay within 10%, got {mean_cer:.4}"
    );
}

fn collect_pngs(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("dataset directory must be readable")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_pngs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "png") {
            out.push(path);
        }
    }
}

fn dataset_dirs() -> Vec<PathBuf> {
    match std::env::var("ORONO_E2E_PAGE_DIRS") {
        Ok(value) if !value.trim().is_empty() => value
            .split(':')
            .filter(|entry| !entry.trim().is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => [
            "eval-local/synthetic",
            "eval-local/long_lines/set",
            "eval-local/long_lines/set127_10",
            "eval-local/drill/kokugo",
        ]
        .iter()
        .map(PathBuf::from)
        .collect(),
    }
}

#[derive(Debug, PartialEq)]
struct PageSignature {
    texts: Vec<String>,
    vertical: usize,
    horizontal: usize,
}

fn page_signature(lines: &[orono_tiny::TextLine]) -> PageSignature {
    PageSignature {
        texts: lines.iter().map(|line| line.text.clone()).collect(),
        vertical: lines
            .iter()
            .filter(|line| line.orientation == orono_tiny::Orientation::Vertical)
            .count(),
        horizontal: lines
            .iter()
            .filter(|line| line.orientation == orono_tiny::Orientation::Horizontal)
            .count(),
    }
}

fn checked_page_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for dataset in dataset_dirs() {
        collect_pngs(&dataset, &mut paths);
    }
    match std::env::var("ORONO_E2E_EXPECTED_PAGES") {
        Ok(value) if !value.trim().is_empty() => {
            let expected: usize = value
                .trim()
                .parse()
                .expect("ORONO_E2E_EXPECTED_PAGES must be a number");
            assert_eq!(
                paths.len(),
                expected,
                "expected {expected} pages from ORONO_E2E_PAGE_DIRS, found {}",
                paths.len()
            );
        }
        _ => assert!(
            !paths.is_empty(),
            "no PNG pages found under ORONO_E2E_PAGE_DIRS"
        ),
    }
    paths
}

fn assert_shared_parity(
    engine: OronoOcr,
    pages: &[image::DynamicImage],
    paths: &[PathBuf],
    label: &str,
) {
    let mut engine = engine;
    let serial: Vec<PageSignature> = pages
        .iter()
        .map(|page| page_signature(&engine.recognize(page).expect("serial recognize")))
        .collect();
    let engine = std::sync::Arc::new(engine);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let concurrent: Vec<std::sync::Mutex<Option<PageSignature>>> = (0..pages.len())
        .map(|_| std::sync::Mutex::new(None))
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let engine = std::sync::Arc::clone(&engine);
            let next = &next;
            let concurrent = &concurrent;
            scope.spawn(move || loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if index >= pages.len() {
                    break;
                }
                let lines = engine
                    .recognize_shared(&pages[index])
                    .expect("concurrent recognize");
                *concurrent[index].lock().unwrap() = Some(page_signature(&lines));
            });
        }
    });
    for (index, serial) in serial.iter().enumerate() {
        let concurrent = concurrent[index].lock().unwrap().take().unwrap();
        assert_eq!(
            &concurrent,
            serial,
            "{label}: page {index} ({}) differs between serial and concurrent runs",
            paths[index].display()
        );
    }
    println!("{label}: {} pages match serial output", pages.len());
}

#[test]
#[ignore = "requires ORONO_MODELS_DIR and eval-local datasets via ORONO_E2E_PAGE_DIRS"]
fn shared_engine_concurrent_pages_match_serial() {
    let dir = models_dir();
    assert!(dir.exists(), "models dir not found: {}", dir.display());
    let paths = checked_page_paths();
    let pages: Vec<image::DynamicImage> = paths
        .iter()
        .map(|path| image::open(path).expect("page must decode"))
        .collect();

    let mut default_engine =
        OronoOcr::from_dir(&dir, OronoConfig::default()).expect("engine must load");
    default_engine.warmup().expect("warmup must succeed");
    assert_shared_parity(default_engine, &pages, &paths, "default");

    let cached_config = OronoConfig::default().with_plan_cache_capacity(Some(4));
    let mut cached_engine =
        OronoOcr::from_dir(&dir, cached_config).expect("cached engine must load");
    cached_engine.warmup().expect("warmup must succeed");
    assert_shared_parity(cached_engine, &pages, &paths, "plan_cache_capacity=Some(4)");
}

#[test]
#[ignore = "requires ORONO_MODELS_DIR and eval-local datasets via ORONO_E2E_PAGE_DIRS"]
fn recognize_pages_matches_serial_recognize_on_all_datasets() {
    let dir = models_dir();
    assert!(dir.exists(), "models dir not found: {}", dir.display());
    let paths = checked_page_paths();
    let pages: Vec<image::DynamicImage> = paths
        .iter()
        .map(|path| image::open(path).expect("page must decode"))
        .collect();

    let mut engine = OronoOcr::from_dir(&dir, OronoConfig::default()).expect("engine must load");
    engine.warmup().expect("warmup must succeed");
    let serial: Vec<PageSignature> = pages
        .iter()
        .map(|page| page_signature(&engine.recognize(page).expect("serial recognize")))
        .collect();
    let results = engine.recognize_pages(pages.iter(), &PagesOptions::default());
    assert_eq!(results.len(), pages.len());
    for (index, (result, expected)) in results.iter().zip(&serial).enumerate() {
        let lines = result
            .as_ref()
            .unwrap_or_else(|err| panic!("page {index} failed: {err}"));
        assert_eq!(
            &page_signature(lines),
            expected,
            "page {index} differs from recognize()"
        );
    }
    println!("recognize_pages: {} pages match recognize()", pages.len());
}
