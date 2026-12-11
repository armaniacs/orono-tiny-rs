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
        let cfg = OronoConfig {
            det_score_threshold: threshold,
            ..OronoConfig::default()
        };
        let err = cfg
            .validate()
            .expect_err("threshold out of range must fail");
        assert!(matches!(err, OronoError::InvalidConfig(_)));
        assert!(!err.to_string().is_empty());
        let _: &dyn Error = &err;
    }

    let zero_batch = OronoConfig {
        max_batch_size: 0,
        ..OronoConfig::default()
    };
    assert!(matches!(
        zero_batch.validate(),
        Err(OronoError::InvalidConfig(_))
    ));

    let zero_area = OronoConfig {
        det_min_area: 0,
        ..OronoConfig::default()
    };
    assert!(matches!(
        zero_area.validate(),
        Err(OronoError::InvalidConfig(_))
    ));

    let zero_threads = OronoConfig {
        intra_threads: Some(0),
        ..OronoConfig::default()
    };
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
        let cfg = OronoConfig {
            det_score_threshold: threshold,
            det_min_area: 1,
            max_batch_size: 1,
            intra_threads: Some(1),
            ..OronoConfig::default()
        };
        assert!(cfg.validate().is_ok());
    }
}
