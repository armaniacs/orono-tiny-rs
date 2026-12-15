use std::error::Error;
use std::path::Path;

use orono_tiny::{
    DetectedLine, ModelBytes, Orientation, OronoConfig, OronoError, OronoOcr, RuntimeKind, TextLine,
};

fn assert_send<T: Send>() {}

#[test]
fn bdd_public_api_types_are_accessible_in_default_pure_rust_build() {
    assert_send::<OronoOcr>();
    assert_send::<OronoConfig>();
    assert_send::<OronoError>();
    assert_send::<DetectedLine>();
    assert_send::<TextLine>();

    let config = OronoConfig::default();
    assert!((config.det_score_threshold - 0.85).abs() < f32::EPSILON);
    assert_eq!(config.det_min_area, 8);
    assert_eq!(config.max_batch_size, 32);
    assert!(config.verify_sha256);
    assert_eq!(config.intra_threads, None);
    assert_eq!(config.plan_cache_capacity, None);
    assert!(!config.exclude_ruby_lines);
    assert!(!config.exact_frame_width);
    assert!(config.validate().is_ok());

    let detected = DetectedLine {
        quad: [[0.0, 0.0], [10.0, 0.0], [10.0, 40.0], [0.0, 40.0]],
        polygon: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 40.0], [0.0, 40.0]],
        orientation: Orientation::Vertical,
        detection_score: 0.95,
    };
    let line = TextLine {
        text: "縦書きテスト".to_string(),
        orientation: detected.orientation,
        quad: detected.quad,
        polygon: detected.polygon,
        detection_score: detected.detection_score,
        recognition_confidence: 0.92,
    };
    assert_eq!(line.orientation, Orientation::Vertical);
    assert_eq!(line.text, "縦書きテスト");

    let _bundle = ModelBytes {
        detector_onnx: &[],
        recognizer_vertical_onnx: &[],
        recognizer_horizontal_onnx: &[],
        vocab_json: &[],
    };
    let _runtime = RuntimeKind::Tract;
}

#[test]
fn bdd_invalid_config_returns_explicit_error_without_panicking() {
    let invalid_thresholds = [-0.01_f32, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    for threshold in invalid_thresholds {
        let cfg = OronoConfig::default().with_det_score_threshold(threshold);
        let err = cfg
            .validate()
            .expect_err("threshold out of range must fail");
        assert!(matches!(err, OronoError::InvalidConfig(_)));
        assert!(!err.to_string().is_empty());
        let _: &dyn Error = &err;
    }

    let zero_batch = OronoConfig::default().with_max_batch_size(0);
    assert!(matches!(
        zero_batch.validate(),
        Err(OronoError::InvalidConfig(_))
    ));

    let zero_area = OronoConfig::default().with_det_min_area(0);
    assert!(matches!(
        zero_area.validate(),
        Err(OronoError::InvalidConfig(_))
    ));

    let zero_threads = OronoConfig::default().with_intra_threads(Some(0));
    assert!(matches!(
        zero_threads.validate(),
        Err(OronoError::InvalidConfig(_))
    ));

    // Entrypoints also validate config before touching files or backends.
    let err = OronoOcr::from_dir(Path::new("/nonexistent"), zero_batch).unwrap_err();
    assert!(matches!(err, OronoError::InvalidConfig(_)));
}

#[test]
fn boundary_config_values_at_valid_limits_succeed() {
    for threshold in [0.0_f32, 1.0_f32] {
        let cfg = OronoConfig::default()
            .with_det_score_threshold(threshold)
            .with_det_min_area(1)
            .with_max_batch_size(1);
        assert!(cfg.validate().is_ok());
    }
}

#[test]
fn bdd_downstream_can_match_non_exhaustive_types_with_wildcards() {
    let err = OronoConfig::default()
        .with_max_batch_size(0)
        .validate()
        .unwrap_err();
    let label = match err {
        OronoError::InvalidConfig(_) => "invalid",
        _ => "other",
    };
    assert_eq!(label, "invalid");

    let kind = match RuntimeKind::default() {
        RuntimeKind::Tract => "tract",
        RuntimeKind::Ort => "ort",
        _ => "unknown",
    };
    assert!(!kind.is_empty());
}

#[test]
fn bdd_builder_sets_all_fields_without_struct_literal() {
    let cfg = OronoConfig::default()
        .with_runtime(RuntimeKind::Tract)
        .with_det_score_threshold(0.7)
        .with_det_min_area(4)
        .with_max_batch_size(16)
        .with_verify_sha256(false)
        .with_intra_threads(None);
    assert!((cfg.det_score_threshold - 0.7).abs() < f32::EPSILON);
    assert_eq!(cfg.det_min_area, 4);
    assert_eq!(cfg.max_batch_size, 16);
    assert!(!cfg.verify_sha256);
    assert!(cfg.validate().is_ok());
}

#[test]
fn bdd_missing_model_dir_error_names_the_path() {
    let err = OronoOcr::from_dir(
        Path::new("/nonexistent/orono-models"),
        OronoConfig::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("/nonexistent/orono-models"));
}

#[test]
fn bdd_model_bytes_debug_is_a_short_summary() {
    let big = vec![0u8; 22 * 1024 * 1024];
    let bytes = ModelBytes {
        detector_onnx: &big,
        recognizer_vertical_onnx: &[],
        recognizer_horizontal_onnx: &[],
        vocab_json: &[],
    };
    let rendered = format!("{bytes:?}");
    assert!(
        rendered.len() < 1024,
        "debug output was {} bytes",
        rendered.len()
    );
    assert!(rendered.contains(&big.len().to_string()));
}

#[cfg(feature = "tract")]
#[test]
fn bdd_tract_runtime_rejects_intra_threads() {
    let cfg = OronoConfig::default().with_intra_threads(Some(8));
    assert!(matches!(
        OronoOcr::from_dir("/nonexistent", cfg),
        Err(OronoError::InvalidConfig(_))
    ));
}

#[cfg(feature = "ort")]
#[test]
fn bdd_ort_runtime_rejects_plan_cache_capacity() {
    let cfg = OronoConfig::default()
        .with_runtime(orono_tiny::RuntimeKind::Ort)
        .with_plan_cache_capacity(Some(0));
    assert!(matches!(
        OronoOcr::from_dir("/nonexistent", cfg),
        Err(OronoError::InvalidConfig(_))
    ));
}

#[test]
fn bdd_plan_cache_capacity_override_is_a_valid_tract_config() {
    for capacity in [Some(0), Some(8), None] {
        assert!(OronoConfig::default()
            .with_plan_cache_capacity(capacity)
            .validate()
            .is_ok());
    }
}

#[test]
fn bdd_exact_frame_width_accepts_default_and_zero_cache_but_rejects_nonzero_cache() {
    assert!(OronoConfig::default()
        .with_exact_frame_width(true)
        .validate()
        .is_ok());
    assert!(OronoConfig::default()
        .with_exact_frame_width(true)
        .with_plan_cache_capacity(Some(0))
        .validate()
        .is_ok());
    assert!(matches!(
        OronoConfig::default()
            .with_exact_frame_width(true)
            .with_plan_cache_capacity(Some(4))
            .validate(),
        Err(OronoError::InvalidConfig(_))
    ));
    let cfg = OronoConfig::default()
        .with_exact_frame_width(true)
        .with_plan_cache_capacity(Some(4));
    assert!(matches!(
        OronoOcr::from_dir("/nonexistent", cfg),
        Err(OronoError::InvalidConfig(_))
    ));
}

#[test]
fn bdd_input_too_large_error_names_dimensions_and_limits() {
    let err = OronoError::InputTooLarge {
        width: 1,
        height: 70_000,
        max_side: 65_535,
        max_pixels: 1 << 27,
    };
    let msg = err.to_string();
    assert!(msg.contains("1x70000"), "{msg}");
    assert!(msg.contains("65535"), "{msg}");
    assert!(msg.contains("134217728"), "{msg}");
}
