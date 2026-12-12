//! Pure evaluation metrics, percentile calculation, PP-OCRv6 Pass/Fail verdict logic,
//! and privacy-preserving (`--redact-text` default) report rendering for PBI-008.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Text normalization applied before Character Error Rate (CER) calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Normalization {
    /// Exact Unicode scalar comparison without normalization.
    None,
    /// Removes all Unicode whitespace (including `\n`, `\r`, ASCII space, and U+3000).
    IgnoreWhitespace,
}

/// Pass/Fail verdict against the design specification (Section 7.2) criteria.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictStatus {
    Pass,
    Fail,
    Pending,
}

impl VerdictStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::Pending => "PENDING",
        }
    }
}

/// Optional baseline summary (e.g. PP-OCRv6 / `pure-onnx-ocr`) for Pass/Fail comparison.
#[derive(Debug, Clone)]
pub struct BaselineSummary {
    pub engine_name: String,
    pub vertical_cer: Option<f64>,
    pub horizontal_cer: Option<f64>,
    pub median_ms: Option<f64>,
}

/// Reproducibility metadata printed in report headers.
#[derive(Debug, Clone, Default)]
pub struct EnvironmentMetadata {
    pub os: String,
    pub arch: String,
    pub runtime: String,
    pub features: String,
    pub intra_threads: Option<usize>,
    pub release_build: bool,
    pub model_sha256: BTreeMap<String, String>,
}

/// Per-page evaluation metrics (raw text fields are always `None` when `redact_text` is enabled).
#[derive(Debug, Clone)]
pub struct PageEvalRecord {
    pub page_id: String,
    pub category: String,
    pub detect_ms: f64,
    pub recognize_ms: f64,
    pub total_ms: f64,
    pub line_count: usize,
    pub vertical_lines: usize,
    pub horizontal_lines: usize,
    pub cer: Option<f64>,
    pub reference_text: Option<String>,
    pub predicted_text: Option<String>,
}

/// Aggregated metrics for a single category (e.g. `vertical_single`, `horizontal`, `vertical_ruby`).
#[derive(Debug, Clone)]
pub struct CategorySummary {
    pub category: String,
    pub pages: usize,
    pub mean_cer: Option<f64>,
    pub median_total_ms: f64,
    pub p95_total_ms: f64,
    pub median_detect_ms: f64,
    pub median_recognize_ms: f64,
    pub total_lines: usize,
}

/// Individual acceptance-criterion judgment against a baseline engine.
#[derive(Debug, Clone)]
pub struct CriterionVerdict {
    pub name: String,
    pub status: VerdictStatus,
    pub detail: String,
}

/// Complete evaluation report across all evaluated pages and categories.
#[derive(Debug, Clone)]
pub struct EvalReport {
    pub env: EnvironmentMetadata,
    pub load_ms: Option<f64>,
    pub redact_text: bool,
    pub overall_mean_cer: Option<f64>,
    pub overall_median_ms: f64,
    pub overall_p95_ms: f64,
    pub categories: Vec<CategorySummary>,
    pub pages: Vec<PageEvalRecord>,
    pub verdicts: Vec<CriterionVerdict>,
}

/// Configuration for offline evaluation from a pre-recorded predictions JSON file.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct OfflineEvalConfig {
    pub dataset_dir: PathBuf,
    pub predictions_json: PathBuf,
    pub baseline: Option<BaselineSummary>,
    pub normalization: Normalization,
    pub redact_text: bool,
    pub require_ground_truth: bool,
}

/// Normalizes text according to `mode`.
pub fn normalize_text(input: &str, mode: Normalization) -> String {
    match mode {
        Normalization::None => input.replace("\r\n", "\n"),
        Normalization::IgnoreWhitespace => input.chars().filter(|c| !c.is_whitespace()).collect(),
    }
}

/// Computes Levenshtein edit distance over Unicode scalar values (`char`).
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Computes Character Error Rate (CER) over Unicode scalar values.
///
/// Returns `0.0` when both normalized strings are empty and `1.0` when reference is empty
/// while hypothesis is non-empty.
pub fn character_error_rate(reference: &str, hypothesis: &str, mode: Normalization) -> f64 {
    let ref_norm = normalize_text(reference, mode);
    let hyp_norm = normalize_text(hypothesis, mode);
    let ref_len = ref_norm.chars().count();
    if ref_len == 0 {
        return if hyp_norm.is_empty() { 0.0 } else { 1.0 };
    }
    levenshtein_distance(&ref_norm, &hyp_norm) as f64 / ref_len as f64
}

/// Computes the sample median (`None` for empty slices; average of middle two for even length).
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) * 0.5)
    }
}

/// Computes the nearest-rank 95th percentile (`None` for empty slices).
pub fn percentile_p95(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((0.95 * sorted.len() as f64).ceil() as usize).saturating_sub(1);
    Some(sorted[rank.min(sorted.len() - 1)])
}

/// Aggregates per-page records into category summaries, overall statistics, and Pass/Fail verdicts.
pub fn build_report(
    env: EnvironmentMetadata,
    load_ms: Option<f64>,
    redact_text: bool,
    mut pages: Vec<PageEvalRecord>,
    baseline: Option<&BaselineSummary>,
) -> EvalReport {
    if redact_text {
        for page in &mut pages {
            page.reference_text = None;
            page.predicted_text = None;
        }
    }

    let mut grouped: BTreeMap<String, Vec<&PageEvalRecord>> = BTreeMap::new();
    for page in &pages {
        grouped.entry(page.category.clone()).or_default().push(page);
    }

    let mut categories = Vec::with_capacity(grouped.len());
    for (category, group) in grouped {
        let totals: Vec<f64> = group.iter().map(|p| p.total_ms).collect();
        let detects: Vec<f64> = group.iter().map(|p| p.detect_ms).collect();
        let recogs: Vec<f64> = group.iter().map(|p| p.recognize_ms).collect();
        let cers: Vec<f64> = group.iter().filter_map(|p| p.cer).collect();
        let mean_cer = if cers.is_empty() {
            None
        } else {
            Some(cers.iter().sum::<f64>() / cers.len() as f64)
        };
        categories.push(CategorySummary {
            category,
            pages: group.len(),
            mean_cer,
            median_total_ms: median(&totals).unwrap_or(0.0),
            p95_total_ms: percentile_p95(&totals).unwrap_or(0.0),
            median_detect_ms: median(&detects).unwrap_or(0.0),
            median_recognize_ms: median(&recogs).unwrap_or(0.0),
            total_lines: group.iter().map(|p| p.line_count).sum(),
        });
    }

    let all_totals: Vec<f64> = pages.iter().map(|p| p.total_ms).collect();
    let all_cers: Vec<f64> = pages.iter().filter_map(|p| p.cer).collect();
    let overall_mean_cer = if all_cers.is_empty() {
        None
    } else {
        Some(all_cers.iter().sum::<f64>() / all_cers.len() as f64)
    };
    let overall_median_ms = median(&all_totals).unwrap_or(0.0);
    let overall_p95_ms = percentile_p95(&all_totals).unwrap_or(0.0);
    let verdicts = evaluate_pass_criteria(&categories, overall_median_ms, baseline);

    EvalReport {
        env,
        load_ms,
        redact_text,
        overall_mean_cer,
        overall_median_ms,
        overall_p95_ms,
        categories,
        pages,
        verdicts,
    }
}

/// Evaluates design spec Section 7.2 Pass/Fail criteria against an optional baseline engine.
///
/// Criteria:
/// 1. Vertical accuracy: mean CER across `vertical*` (excluding `vertical_ruby`) strictly lower than baseline.
/// 2. Horizontal accuracy: mean CER degradation `<= +1.0pt` (`+0.01`) vs baseline.
/// 3. CPU speed: overall median `ms/page <= baseline_median_ms` (equal or faster).
pub fn evaluate_pass_criteria(
    categories: &[CategorySummary],
    overall_median_ms: f64,
    baseline: Option<&BaselineSummary>,
) -> Vec<CriterionVerdict> {
    let Some(base) = baseline else {
        return vec![
            CriterionVerdict {
                name: "縦書き精度 (対 PP-OCRv6)".to_string(),
                status: VerdictStatus::Pending,
                detail: "ベースライン未指定 (--baseline-json で指定)".to_string(),
            },
            CriterionVerdict {
                name: "横書き精度 (対 PP-OCRv6, 悪化 <= +1.0pt)".to_string(),
                status: VerdictStatus::Pending,
                detail: "ベースライン未指定 (--baseline-json で指定)".to_string(),
            },
            CriterionVerdict {
                name: "CPU 速度 (中央値 ms/page <= PP-OCRv6)".to_string(),
                status: VerdictStatus::Pending,
                detail: "ベースライン未指定 (--baseline-json で指定)".to_string(),
            },
        ];
    };

    let vert_cers: Vec<f64> = categories
        .iter()
        .filter(|c| c.category.starts_with("vertical") && !c.category.contains("ruby"))
        .filter_map(|c| c.mean_cer)
        .collect();
    let vert_mean = if vert_cers.is_empty() {
        None
    } else {
        Some(vert_cers.iter().sum::<f64>() / vert_cers.len() as f64)
    };

    let horiz_cers: Vec<f64> = categories
        .iter()
        .filter(|c| c.category.starts_with("horizontal"))
        .filter_map(|c| c.mean_cer)
        .collect();
    let horiz_mean = if horiz_cers.is_empty() {
        None
    } else {
        Some(horiz_cers.iter().sum::<f64>() / horiz_cers.len() as f64)
    };

    let mut verdicts = Vec::with_capacity(3);

    // 1. Vertical accuracy
    verdicts.push(match (vert_mean, base.vertical_cer) {
        (Some(orono_v), Some(base_v)) => {
            let pass = orono_v < base_v;
            let delta_pt = (orono_v - base_v) * 100.0;
            CriterionVerdict {
                name: format!("縦書き精度 (対 {})", base.engine_name),
                status: if pass {
                    VerdictStatus::Pass
                } else {
                    VerdictStatus::Fail
                },
                detail: format!(
                    "orono={:.2}% vs {}={:.2}% (差分 {:+.2}pt; 基準: 改善)",
                    orono_v * 100.0,
                    base.engine_name,
                    base_v * 100.0,
                    delta_pt
                ),
            }
        }
        _ => CriterionVerdict {
            name: format!("縦書き精度 (対 {})", base.engine_name),
            status: VerdictStatus::Pending,
            detail: "縦書きカテゴリまたはベースライン縦書き CER が不足".to_string(),
        },
    });

    // 2. Horizontal accuracy (degradation <= +1.0pt = 0.01)
    verdicts.push(match (horiz_mean, base.horizontal_cer) {
        (Some(orono_h), Some(base_h)) => {
            let delta = orono_h - base_h;
            let pass = delta <= 0.01 + 1e-12;
            CriterionVerdict {
                name: format!("横書き精度 (対 {}, 悪化 <= +1.0pt)", base.engine_name),
                status: if pass {
                    VerdictStatus::Pass
                } else {
                    VerdictStatus::Fail
                },
                detail: format!(
                    "orono={:.2}% vs {}={:.2}% (差分 {:+.2}pt; 基準: <= +1.00pt)",
                    orono_h * 100.0,
                    base.engine_name,
                    base_h * 100.0,
                    delta * 100.0
                ),
            }
        }
        _ => CriterionVerdict {
            name: format!("横書き精度 (対 {}, 悪化 <= +1.0pt)", base.engine_name),
            status: VerdictStatus::Pending,
            detail: "横書きカテゴリまたはベースライン横書き CER が不足".to_string(),
        },
    });

    // 3. CPU speed
    verdicts.push(match base.median_ms {
        Some(base_ms) if base_ms > 0.0 && overall_median_ms > 0.0 => {
            let pass = overall_median_ms <= base_ms + 1e-9;
            let speedup = base_ms / overall_median_ms;
            CriterionVerdict {
                name: format!("CPU 速度 (中央値 <= {})", base.engine_name),
                status: if pass {
                    VerdictStatus::Pass
                } else {
                    VerdictStatus::Fail
                },
                detail: format!(
                    "orono={overall_median_ms:.1}ms vs {}={base_ms:.1}ms ({speedup:.2}x; 基準: >= 1.00x)",
                    base.engine_name
                ),
            }
        }
        _ => CriterionVerdict {
            name: format!("CPU 速度 (中央値 <= {})", base.engine_name),
            status: VerdictStatus::Pending,
            detail: "ベースライン速度または計測ページが不足".to_string(),
        },
    });

    verdicts
}

/// Parses a baseline comparison JSON file (`engine_name`, `vertical_cer`, `horizontal_cer`, `median_ms`).
#[allow(dead_code)]
pub fn load_baseline_json(path: &Path) -> Result<BaselineSummary, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read baseline JSON {}: {e}", path.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("failed to parse baseline JSON {}: {e}", path.display()))?;
    Ok(BaselineSummary {
        engine_name: val
            .get("engine_name")
            .and_then(Value::as_str)
            .unwrap_or("PP-OCRv6")
            .to_string(),
        vertical_cer: val.get("vertical_cer").and_then(Value::as_f64),
        horizontal_cer: val.get("horizontal_cer").and_then(Value::as_f64),
        median_ms: val.get("median_ms").and_then(Value::as_f64),
    })
}

/// Resolves ground-truth `.txt` file for `(category, page_id)` under `dataset_dir`.
pub fn resolve_ground_truth_path(dataset_dir: &Path, category: &str, page_id: &str) -> PathBuf {
    let nested = dataset_dir.join(category).join(format!("{page_id}.txt"));
    if nested.exists() {
        return nested;
    }
    dataset_dir.join(format!("{page_id}.txt"))
}

/// Evaluates pre-recorded predictions JSON against ground-truth `.txt` files in `dataset_dir`.
#[allow(dead_code)]
pub fn run_offline_evaluation(cfg: &OfflineEvalConfig) -> Result<EvalReport, String> {
    let raw = fs::read_to_string(&cfg.predictions_json).map_err(|e| {
        format!(
            "failed to read predictions JSON {}: {e}",
            cfg.predictions_json.display()
        )
    })?;
    let root: Value = serde_json::from_str(&raw).map_err(|e| {
        format!(
            "failed to parse predictions JSON {}: {e}",
            cfg.predictions_json.display()
        )
    })?;

    let runtime = root
        .get("runtime")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let load_ms = root.get("load_ms").and_then(Value::as_f64);
    let pages_val = root
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| "predictions JSON must contain a `pages` array".to_string())?;

    let mut records = Vec::with_capacity(pages_val.len());
    for item in pages_val {
        let page_id = item
            .get("page_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "each page entry requires string `page_id`".to_string())?
            .to_string();
        let category = item
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        let detect_ms = item.get("detect_ms").and_then(Value::as_f64).unwrap_or(0.0);
        let recognize_ms = item
            .get("recognize_ms")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let total_ms = item
            .get("total_ms")
            .and_then(Value::as_f64)
            .unwrap_or(detect_ms + recognize_ms);
        let line_count = item.get("line_count").and_then(Value::as_u64).unwrap_or(0) as usize;
        let vertical_lines = item
            .get("vertical_lines")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let horizontal_lines = item
            .get("horizontal_lines")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let predicted = item
            .get("predicted_text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let gt_path = resolve_ground_truth_path(&cfg.dataset_dir, &category, &page_id);
        let gt_text =
            if gt_path.exists() {
                Some(fs::read_to_string(&gt_path).map_err(|e| {
                    format!("failed to read ground truth {}: {e}", gt_path.display())
                })?)
            } else if cfg.require_ground_truth {
                return Err(format!(
                    "missing ground truth file for page `{page_id}` (expected {})",
                    gt_path.display()
                ));
            } else {
                None
            };

        let cer = gt_text
            .as_deref()
            .map(|gt| character_error_rate(gt, &predicted, cfg.normalization));

        records.push(PageEvalRecord {
            page_id,
            category,
            detect_ms,
            recognize_ms,
            total_ms,
            line_count,
            vertical_lines,
            horizontal_lines,
            cer,
            reference_text: if cfg.redact_text { None } else { gt_text },
            predicted_text: if cfg.redact_text {
                None
            } else {
                Some(predicted)
            },
        });
    }

    let env = EnvironmentMetadata {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        runtime,
        features: "offline-predictions".to_string(),
        intra_threads: None,
        release_build: !cfg!(debug_assertions),
        model_sha256: BTreeMap::new(),
    };

    Ok(build_report(
        env,
        load_ms,
        cfg.redact_text,
        records,
        cfg.baseline.as_ref(),
    ))
}

/// Serializes `report` to formatted JSON (raw text fields are omitted when `report.redact_text` is true).
pub fn render_report_json(report: &EvalReport) -> String {
    let pages_json: Vec<Value> = report
        .pages
        .iter()
        .map(|p| {
            let mut obj = json!({
                "page_id": p.page_id,
                "category": p.category,
                "detect_ms": p.detect_ms,
                "recognize_ms": p.recognize_ms,
                "total_ms": p.total_ms,
                "line_count": p.line_count,
                "vertical_lines": p.vertical_lines,
                "horizontal_lines": p.horizontal_lines,
                "cer": p.cer,
            });
            if !report.redact_text {
                if let Some(map) = obj.as_object_mut() {
                    map.insert("reference_text".to_string(), json!(p.reference_text));
                    map.insert("predicted_text".to_string(), json!(p.predicted_text));
                }
            }
            obj
        })
        .collect();

    let categories_json: Vec<Value> = report
        .categories
        .iter()
        .map(|c| {
            json!({
                "category": c.category,
                "pages": c.pages,
                "mean_cer": c.mean_cer,
                "median_total_ms": c.median_total_ms,
                "p95_total_ms": c.p95_total_ms,
                "median_detect_ms": c.median_detect_ms,
                "median_recognize_ms": c.median_recognize_ms,
                "total_lines": c.total_lines,
            })
        })
        .collect();

    let verdicts_json: Vec<Value> = report
        .verdicts
        .iter()
        .map(|v| {
            json!({
                "name": v.name,
                "status": v.status.as_str(),
                "detail": v.detail,
            })
        })
        .collect();

    let root = json!({
        "environment": {
            "os": report.env.os,
            "arch": report.env.arch,
            "runtime": report.env.runtime,
            "features": report.env.features,
            "intra_threads": report.env.intra_threads,
            "release_build": report.env.release_build,
            "model_sha256": report.env.model_sha256,
        },
        "load_ms": report.load_ms,
        "redact_text": report.redact_text,
        "overall": {
            "pages": report.pages.len(),
            "mean_cer": report.overall_mean_cer,
            "median_ms": report.overall_median_ms,
            "p95_ms": report.overall_p95_ms,
        },
        "categories": categories_json,
        "verdicts": verdicts_json,
        "pages": pages_json,
    });

    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string())
}

/// Renders `report` to a human-readable Markdown summary table (no raw text when redacted).
pub fn render_report_markdown(report: &EvalReport) -> String {
    let mut out = String::new();
    out.push_str("# Orono Tiny 評価レポート\n\n");
    out.push_str("## 実行環境\n\n");
    out.push_str(&format!(
        "- OS / Arch: `{}` / `{}`\n",
        report.env.os, report.env.arch
    ));
    out.push_str(&format!("- Runtime: `{}`\n", report.env.runtime));
    out.push_str(&format!("- Features: `{}`\n", report.env.features));
    out.push_str(&format!(
        "- Build: `{}`\n",
        if report.env.release_build {
            "release"
        } else {
            "debug (WARNING: not representative for speed)"
        }
    ));
    if let Some(t) = report.env.intra_threads {
        out.push_str(&format!("- Intra Threads: `{t}`\n"));
    }
    if let Some(load) = report.load_ms {
        out.push_str(&format!("- Initial Load: `{load:.1} ms`\n"));
    }
    out.push_str(&format!("- Redact Text: `{}`\n", report.redact_text));
    if !report.env.model_sha256.is_empty() {
        out.push_str("- Model SHA-256:\n");
        for (file, hash) in &report.env.model_sha256 {
            out.push_str(&format!("  - `{file}`: `{hash}`\n"));
        }
    }

    out.push_str("\n## 全体サマリ\n\n");
    out.push_str(&format!("- 評価ページ数: `{}`\n", report.pages.len()));
    if let Some(cer) = report.overall_mean_cer {
        out.push_str(&format!("- 全体平均 CER: `{:.2}%`\n", cer * 100.0));
    }
    out.push_str(&format!(
        "- 1 頁処理時間: 中央値 `{:.1} ms` / p95 `{:.1} ms`\n",
        report.overall_median_ms, report.overall_p95_ms
    ));

    out.push_str("\n## カテゴリ別集計\n\n");
    out.push_str("| カテゴリ | 頁数 | 平均 CER | 中央値 (ms) | p95 (ms) | 検出中央値 (ms) | 認識中央値 (ms) | 検出総行数 |\n");
    out.push_str("|---|---:|---:|---:|---:|---:|---:|---:|\n");
    for c in &report.categories {
        let cer_str = c
            .mean_cer
            .map(|v| format!("{:.2}%", v * 100.0))
            .unwrap_or_else(|| "N/A".to_string());
        out.push_str(&format!(
            "| `{}` | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {} |\n",
            c.category,
            c.pages,
            cer_str,
            c.median_total_ms,
            c.p95_total_ms,
            c.median_detect_ms,
            c.median_recognize_ms,
            c.total_lines
        ));
    }

    out.push_str("\n## 合格基準判定（設計書セクション 7.2）\n\n");
    out.push_str("| 項目 | 判定 | 詳細 |\n");
    out.push_str("|---|---|---|\n");
    for v in &report.verdicts {
        out.push_str(&format!(
            "| {} | **{}** | {} |\n",
            v.name,
            v.status.as_str(),
            v.detail
        ));
    }

    out.push_str("\n## ページ別計測\n\n");
    out.push_str(
        "| Page ID | カテゴリ | CER | 合計 (ms) | 検出 (ms) | 認識 (ms) | 行数 (縦/横) |\n",
    );
    out.push_str("|---|---|---:|---:|---:|---:|---:|\n");
    for p in &report.pages {
        let cer_str = p
            .cer
            .map(|v| format!("{:.2}%", v * 100.0))
            .unwrap_or_else(|| "N/A".to_string());
        out.push_str(&format!(
            "| `{}` | `{}` | {} | {:.1} | {:.1} | {:.1} | {} ({}/{}) |\n",
            p.page_id,
            p.category,
            cer_str,
            p.total_ms,
            p.detect_ms,
            p.recognize_ms,
            p.line_count,
            p.vertical_lines,
            p.horizontal_lines
        ));
    }

    out
}
