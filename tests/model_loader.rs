//! BDD integration tests for PBI-003 (offline model bundle loader, SHA-256 verification, and vocab parser).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use orono_tiny::{ModelBytes, OronoConfig, OronoError, OronoOcr};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("orono_tiny_{prefix}_{pid}_{id}"));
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

fn valid_synthetic_vocab_json() -> Vec<u8> {
    let mut entries = Vec::with_capacity(8708);
    entries.push(String::new()); // index 0 = CTC blank
    entries.push("𡸴".to_string()); // U+21E34 (4-byte UTF-8 CJK Ext B)
    for i in 2..8708 {
        entries.push(format!("c{i}"));
    }
    serde_json::to_vec(&entries).expect("serialize synthetic vocab")
}

fn write_synthetic_bundle(dir: &Path, vocab: &[u8]) {
    fs::write(dir.join("koume_int8_light.onnx"), b"fake-koume").unwrap();
    fs::write(dir.join("kibinago_v_int8.onnx"), b"fake-kib-v").unwrap();
    fs::write(dir.join("kibinago_h_int8.onnx"), b"fake-kib-h").unwrap();
    fs::write(dir.join("vocab.json"), vocab).unwrap();
}

#[test]
fn bdd_missing_model_file_returns_missing_model_file_error() {
    let dir = TempDir::new("missing");
    fs::write(dir.path().join("koume_int8_light.onnx"), b"x").unwrap();
    // Omit kibinago_v_int8.onnx, kibinago_h_int8.onnx, vocab.json

    let err = OronoOcr::from_dir(dir.path(), OronoConfig::default()).unwrap_err();
    match err {
        OronoError::MissingModelFile(path) => {
            assert!(
                path.ends_with("kibinago_v_int8.onnx"),
                "unexpected missing path: {}",
                path.display()
            );
        }
        other => panic!("expected MissingModelFile, got {other:?}"),
    }
}

#[test]
fn bdd_tampered_file_rejected_by_sha256_in_from_dir_and_from_bytes() {
    let vocab = valid_synthetic_vocab_json();
    let dir = TempDir::new("tamper");
    write_synthetic_bundle(dir.path(), &vocab);

    let cfg = OronoConfig {
        verify_sha256: true,
        ..OronoConfig::default()
    };

    let err_dir = OronoOcr::from_dir(dir.path(), cfg.clone()).unwrap_err();
    match &err_dir {
        OronoError::ChecksumMismatch {
            file,
            expected,
            actual,
        } => {
            assert_eq!(file, "koume_int8_light.onnx");
            assert_eq!(
                expected,
                "a4ff316e1589d714961e9cab3c95c884ecc2a5765f5fad72c517ceaf92b6750e"
            );
            assert_ne!(expected, actual);
            assert_eq!(actual.len(), 64);
        }
        other => panic!("expected ChecksumMismatch from from_dir, got {other:?}"),
    }

    let bundle = ModelBytes {
        detector_onnx: b"fake-koume",
        recognizer_vertical_onnx: b"fake-kib-v",
        recognizer_horizontal_onnx: b"fake-kib-h",
        vocab_json: &vocab,
    };
    let err_bytes = OronoOcr::from_bytes(bundle, cfg).unwrap_err();
    match &err_bytes {
        OronoError::ChecksumMismatch {
            file,
            expected,
            actual,
        } => {
            assert_eq!(file, "koume_int8_light.onnx");
            assert_eq!(
                expected,
                "a4ff316e1589d714961e9cab3c95c884ecc2a5765f5fad72c517ceaf92b6750e"
            );
            assert_ne!(expected, actual);
        }
        other => panic!("expected ChecksumMismatch from from_bytes, got {other:?}"),
    }
}

#[test]
fn bdd_verify_sha256_false_skips_checksum_and_enforces_vocab_contract() {
    let valid_vocab = valid_synthetic_vocab_json();
    let dir = TempDir::new("custom_ok");
    write_synthetic_bundle(dir.path(), &valid_vocab);

    let cfg = OronoConfig {
        verify_sha256: false,
        ..OronoConfig::default()
    };

    // Valid custom bundle passes SHA-256 skip + vocab contract and proceeds to backend init.
    let err_dir = OronoOcr::from_dir(dir.path(), cfg.clone()).unwrap_err();
    assert!(
        matches!(err_dir, OronoError::BackendInit(_)),
        "expected BackendInit after valid bundle load, got {err_dir:?}"
    );

    let bundle = ModelBytes {
        detector_onnx: b"fake-koume",
        recognizer_vertical_onnx: b"fake-kib-v",
        recognizer_horizontal_onnx: b"fake-kib-h",
        vocab_json: &valid_vocab,
    };
    let err_bytes = OronoOcr::from_bytes(bundle, cfg.clone()).unwrap_err();
    assert!(
        matches!(err_bytes, OronoError::BackendInit(_)),
        "expected BackendInit after valid from_bytes load, got {err_bytes:?}"
    );

    // Invalid vocab (wrong length) is rejected with InvalidVocab in both from_dir and from_bytes.
    let bad_vocab = br#"["", "a", "b"]"#;
    let bad_dir = TempDir::new("custom_bad_vocab");
    write_synthetic_bundle(bad_dir.path(), bad_vocab);
    let err_bad_dir = OronoOcr::from_dir(bad_dir.path(), cfg.clone()).unwrap_err();
    assert!(
        matches!(err_bad_dir, OronoError::InvalidVocab(_)),
        "expected InvalidVocab from from_dir, got {err_bad_dir:?}"
    );

    let bad_bundle = ModelBytes {
        detector_onnx: b"fake-koume",
        recognizer_vertical_onnx: b"fake-kib-v",
        recognizer_horizontal_onnx: b"fake-kib-h",
        vocab_json: bad_vocab,
    };
    let err_bad_bytes = OronoOcr::from_bytes(bad_bundle, cfg).unwrap_err();
    assert!(
        matches!(err_bad_bytes, OronoError::InvalidVocab(_)),
        "expected InvalidVocab from from_bytes, got {err_bad_bytes:?}"
    );
}

#[test]
#[ignore = "requires local Orono Tiny official 4 files via ORONO_MODELS_DIR"]
fn real_official_bundle_passes_sha256_and_vocab_validation() {
    let dir = std::env::var("ORONO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("orono-tiny-models"));
    assert!(
        dir.exists(),
        "models directory not found: {}",
        dir.display()
    );

    // With official 4 files, SHA-256 and vocab validation succeed and reach BackendInit (PBI-006).
    let err = OronoOcr::from_dir(&dir, OronoConfig::default()).unwrap_err();
    assert!(
        matches!(err, OronoError::BackendInit(_)),
        "expected official bundle to pass SHA-256 + vocab and reach BackendInit, got {err:?}"
    );
}
