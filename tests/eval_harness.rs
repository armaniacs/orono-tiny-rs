//! Unit, integration, and E2E tests for PBI-008 (evaluation harness, CER, percentiles,
//! Pass/Fail criteria vs PP-OCRv6, and `--redact-text` privacy guarantee).

#[path = "../examples/eval_bench/metrics.rs"]
mod eval_metrics;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use eval_metrics::{
    character_error_rate, evaluate_pass_criteria, levenshtein_distance, median, percentile_p95,
    render_report_json, render_report_markdown, run_offline_evaluation, BaselineSummary,
    CategorySummary, Normalization, OfflineEvalConfig, VerdictStatus,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "orono_tiny_eval_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn cer_unit_boundaries_and_unicode_normalization() {
    assert_eq!(character_error_rate("", "", Normalization::None), 0.0);
    assert_eq!(character_error_rate("", "あ", Normalization::None), 1.0);
    assert_eq!(
        character_error_rate("日本語", "日本語", Normalization::None),
        0.0
    );
    assert_eq!(
        character_error_rate("あいう", "かきく", Normalization::None),
        1.0
    );

    // Supplementary CJK Extension B (4-byte UTF-8) + combining character counted by Unicode scalar value
    assert_eq!(levenshtein_distance("𡸴あ", "𡸴い"), 1);
    assert!((character_error_rate("𡸴あ", "𡸴い", Normalization::None) - 0.5).abs() < 1e-9);

    // Whitespace/newline normalization
    assert_eq!(
        character_error_rate(
            "日本語\n縦横　混在",
            "日本語 縦横混在",
            Normalization::IgnoreWhitespace
        ),
        0.0
    );
    assert!(character_error_rate("日本語\n縦横", "日本語縦横", Normalization::None) > 0.0);
}

#[test]
fn percentile_unit_boundaries() {
    assert_eq!(median(&[]), None);
    assert_eq!(percentile_p95(&[]), None);

    assert_eq!(median(&[42.0]), Some(42.0));
    assert_eq!(percentile_p95(&[42.0]), Some(42.0));

    // Odd count (unsorted input)
    assert_eq!(median(&[30.0, 10.0, 20.0]), Some(20.0));
    // Even count -> average of two middle values
    assert_eq!(median(&[40.0, 10.0, 30.0, 20.0]), Some(25.0));

    // 20 values: 1.0..=20.0 -> p95 nearest-rank index ceil(0.95*20)-1 = 18 -> 19.0
    let seq: Vec<f64> = (1..=20).map(|x| x as f64).collect();
    assert_eq!(percentile_p95(&seq), Some(19.0));
}

#[test]
fn pass_criteria_verdicts_check_vertical_horizontal_and_speed_boundaries() {
    let cats = vec![
        CategorySummary {
            category: "vertical_single".to_string(),
            pages: 5,
            mean_cer: Some(0.020), // 2.0%
            median_total_ms: 800.0,
            p95_total_ms: 950.0,
            median_detect_ms: 600.0,
            median_recognize_ms: 200.0,
            total_lines: 50,
        },
        CategorySummary {
            category: "horizontal".to_string(),
            pages: 5,
            mean_cer: Some(0.030), // 3.0% (+1.0pt exact boundary vs 2.0%)
            median_total_ms: 700.0,
            p95_total_ms: 850.0,
            median_detect_ms: 550.0,
            median_recognize_ms: 150.0,
            total_lines: 40,
        },
    ];

    let baseline_pass = BaselineSummary {
        engine_name: "PP-OCRv6".to_string(),
        vertical_cer: Some(0.050),   // 5.0% -> 2.0% is improved -> PASS
        horizontal_cer: Some(0.020), // 2.0% -> +1.0pt exact boundary -> PASS
        median_ms: Some(750.0),      // equal speed -> PASS
    };
    let verdicts = evaluate_pass_criteria(&cats, 750.0, Some(&baseline_pass));
    assert_eq!(verdicts.len(), 3);
    assert!(
        verdicts.iter().all(|v| v.status == VerdictStatus::Pass),
        "expected all PASS at exact boundaries, got {verdicts:?}"
    );

    // Slightly worse than +1.0pt on horizontal and slower than baseline -> FAIL
    let baseline_fail = BaselineSummary {
        engine_name: "PP-OCRv6".to_string(),
        vertical_cer: Some(0.015),   // worse than 1.5% -> FAIL
        horizontal_cer: Some(0.019), // +1.1pt > +1.0pt -> FAIL
        median_ms: Some(700.0),      // 750ms > 700ms -> FAIL
    };
    let verdicts_fail = evaluate_pass_criteria(&cats, 750.0, Some(&baseline_fail));
    assert!(
        verdicts_fail
            .iter()
            .all(|v| v.status == VerdictStatus::Fail),
        "expected all FAIL beyond thresholds, got {verdicts_fail:?}"
    );
}

#[test]
fn bdd_offline_eval_generates_category_cer_latency_and_redacts_text_by_default() {
    let dir = TempDir::new("bdd_redact");
    let v_dir = dir.path().join("vertical_single");
    let h_dir = dir.path().join("horizontal");
    fs::create_dir_all(&v_dir).unwrap();
    fs::create_dir_all(&h_dir).unwrap();

    // Sensitive-looking synthetic phrases that MUST NOT leak when redact_text = true
    let secret_v = "機密テスト縦書き本文";
    let secret_h = "機密テスト横書き本文";
    fs::write(v_dir.join("p01.txt"), secret_v).unwrap();
    fs::write(h_dir.join("p02.txt"), secret_h).unwrap();

    let preds_path = dir.path().join("predictions.json");
    let preds_json = serde_json::json!({
        "runtime": "tract",
        "load_ms": 420.0,
        "pages": [
            {
                "page_id": "p01",
                "category": "vertical_single",
                "detect_ms": 600.0,
                "recognize_ms": 120.0,
                "line_count": 3,
                "vertical_lines": 3,
                "horizontal_lines": 0,
                "predicted_text": secret_v
            },
            {
                "page_id": "p02",
                "category": "horizontal",
                "detect_ms": 580.0,
                "recognize_ms": 100.0,
                "line_count": 2,
                "vertical_lines": 0,
                "horizontal_lines": 2,
                "predicted_text": "機密テスト横書き本"
            }
        ]
    });
    fs::write(&preds_path, serde_json::to_vec_pretty(&preds_json).unwrap()).unwrap();

    let baseline = BaselineSummary {
        engine_name: "PP-OCRv6".to_string(),
        vertical_cer: Some(0.12),
        horizontal_cer: Some(0.10),
        median_ms: Some(1200.0),
    };

    let cfg = OfflineEvalConfig {
        dataset_dir: dir.path().to_path_buf(),
        predictions_json: preds_path,
        baseline: Some(baseline),
        normalization: Normalization::IgnoreWhitespace,
        redact_text: true,
        require_ground_truth: true,
    };

    let report = run_offline_evaluation(&cfg).expect("offline eval must succeed");
    assert_eq!(report.pages.len(), 2);
    assert_eq!(report.categories.len(), 2);
    assert!(report
        .verdicts
        .iter()
        .all(|v| v.status == VerdictStatus::Pass));

    let json_out = render_report_json(&report);
    let md_out = render_report_markdown(&report);

    // Privacy guarantee: neither JSON nor Markdown contains raw text when redact_text = true
    assert!(!json_out.contains(secret_v));
    assert!(!json_out.contains(secret_h));
    assert!(!md_out.contains(secret_v));
    assert!(!md_out.contains(secret_h));
    assert!(md_out.contains("vertical_single"));
    assert!(md_out.contains("horizontal"));
    assert!(md_out.contains("PASS"));
}

#[test]
fn bdd_missing_ground_truth_returns_clear_error_when_required() {
    let dir = TempDir::new("missing_gt");
    fs::create_dir_all(dir.path().join("horizontal")).unwrap();
    let preds_path = dir.path().join("predictions.json");
    let preds_json = serde_json::json!({
        "runtime": "tract",
        "load_ms": 100.0,
        "pages": [
            {
                "page_id": "missing_page",
                "category": "horizontal",
                "detect_ms": 500.0,
                "recognize_ms": 50.0,
                "line_count": 1,
                "vertical_lines": 0,
                "horizontal_lines": 1,
                "predicted_text": "テスト"
            }
        ]
    });
    fs::write(&preds_path, serde_json::to_vec(&preds_json).unwrap()).unwrap();

    let cfg = OfflineEvalConfig {
        dataset_dir: dir.path().to_path_buf(),
        predictions_json: preds_path,
        baseline: None,
        normalization: Normalization::IgnoreWhitespace,
        redact_text: true,
        require_ground_truth: true,
    };

    let err = run_offline_evaluation(&cfg).unwrap_err();
    assert!(
        err.contains("missing_page"),
        "expected missing page id in error, got: {err}"
    );
}
