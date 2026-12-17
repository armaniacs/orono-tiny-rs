//! BDD integration tests for PBI-003 (offline model bundle loader, SHA-256 verification, and vocab parser).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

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

    let cfg = OronoConfig::default().with_verify_sha256(true);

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

    let cfg = OronoConfig::default().with_verify_sha256(false);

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
fn bdd_oversized_model_file_rejected_before_reading() {
    let dir = TempDir::new("oversized");
    write_synthetic_bundle(dir.path(), &valid_synthetic_vocab_json());
    // Apparent size of 4 TiB with no allocated blocks. Reading it would exhaust memory,
    // so the error must come from the metadata check and not from the read.
    let detector = dir.path().join("koume_int8_light.onnx");
    fs::OpenOptions::new()
        .write(true)
        .open(&detector)
        .unwrap()
        .set_len(4 << 40)
        .unwrap();

    let err = OronoOcr::from_dir(dir.path(), OronoConfig::default()).unwrap_err();
    match err {
        OronoError::Io {
            operation,
            path,
            source,
        } => {
            assert_eq!(operation, "reading model file");
            assert_eq!(path, detector);
            assert_eq!(source.kind(), io::ErrorKind::InvalidData);
        }
        other => panic!("expected Io error for oversized file, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn bdd_fifo_model_path_rejected_without_blocking() {
    let dir = TempDir::new("fifo_path");
    write_synthetic_bundle(dir.path(), &valid_synthetic_vocab_json());
    let fifo = dir.path().join("kibinago_v_int8.onnx");
    fs::remove_file(&fifo).unwrap();
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());

    let (tx, rx) = mpsc::channel();
    let dir_path = dir.path().to_path_buf();
    thread::spawn(move || {
        let _ = tx.send(OronoOcr::from_dir(&dir_path, OronoConfig::default()).err());
    });
    let err = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("from_dir must not block on a FIFO")
        .expect("from_dir must fail for a FIFO model path");
    assert!(
        matches!(err, OronoError::Io { .. }),
        "expected Io error for FIFO, got {err:?}"
    );
}

#[test]
fn bdd_from_bytes_rejects_oversized_vocab_before_checksum_or_parse() {
    // VOCAB_MAX_BYTES is 8 MiB; one byte over must fail before SHA-256 or JSON parsing.
    let oversized = vec![b' '; (8 * 1024 * 1024) + 1];
    for verify_sha256 in [true, false] {
        let cfg = OronoConfig::default().with_verify_sha256(verify_sha256);
        let bundle = ModelBytes {
            detector_onnx: b"fake-koume",
            recognizer_vertical_onnx: b"fake-kib-v",
            recognizer_horizontal_onnx: b"fake-kib-h",
            vocab_json: &oversized,
        };
        let err = OronoOcr::from_bytes(bundle, cfg).unwrap_err();
        match err {
            OronoError::ModelFormat { file, reason } => {
                assert_eq!(file, "vocab.json");
                assert!(
                    reason.contains("limit"),
                    "reason must explain the size limit, got: {reason}"
                );
            }
            other => panic!(
                "expected ModelFormat for oversized vocab (verify_sha256={verify_sha256}), got {other:?}"
            ),
        }
    }
}

#[test]
fn bdd_from_bytes_empty_onnx_keeps_empty_file_reason() {
    let vocab = valid_synthetic_vocab_json();
    let cfg = OronoConfig::default().with_verify_sha256(false);
    let bundle = ModelBytes {
        detector_onnx: b"",
        recognizer_vertical_onnx: b"fake-kib-v",
        recognizer_horizontal_onnx: b"fake-kib-h",
        vocab_json: &vocab,
    };
    let err = OronoOcr::from_bytes(bundle, cfg).unwrap_err();
    match err {
        OronoError::ModelFormat { file, reason } => {
            assert_eq!(file, "koume_int8_light.onnx");
            assert_eq!(reason, "file is empty");
        }
        other => panic!("expected ModelFormat for empty ONNX, got {other:?}"),
    }
}

// Without the tract feature `from_dir` fails with UnsupportedRuntime for the
// default runtime, so a successful load cannot be checked.
#[cfg(feature = "tract")]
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

    if let Err(err) = OronoOcr::from_dir(&dir, OronoConfig::default()) {
        panic!("expected official bundle to pass SHA-256 + vocab and load, got {err:?}");
    }
}

#[test]
fn bdd_empty_model_file_without_verification_is_model_format_not_backend_init() {
    let vocab = valid_synthetic_vocab_json();
    let dir = TempDir::new("empty_model");
    write_synthetic_bundle(dir.path(), &vocab);
    fs::write(dir.path().join("kibinago_v_int8.onnx"), b"").unwrap();

    let cfg = OronoConfig::default().with_verify_sha256(false);
    let err = OronoOcr::from_dir(dir.path(), cfg).unwrap_err();
    assert!(
        matches!(&err, OronoError::ModelFormat { file, .. } if file == "kibinago_v_int8.onnx"),
        "expected ModelFormat, got {err:?}"
    );
}
