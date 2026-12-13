use std::fs;
use std::io;
use std::path::Path;

use crate::error::OronoError;
use crate::manifest::{
    verify_digest, ExpectedChecksums, DETECTOR_FILENAME, OFFICIAL_CHECKSUMS,
    RECOGNIZER_HORIZONTAL_FILENAME, RECOGNIZER_VERTICAL_FILENAME, VOCAB_FILENAME,
};
use crate::types::ModelBytes;
use crate::vocab::Vocab;

/// Loaded and verified Orono Tiny model weights and CTC vocabulary.
#[derive(Clone)]
pub(crate) struct ModelBundle {
    #[allow(dead_code)]
    pub(crate) detector_onnx: Vec<u8>,
    #[allow(dead_code)]
    pub(crate) recognizer_vertical_onnx: Vec<u8>,
    #[allow(dead_code)]
    pub(crate) recognizer_horizontal_onnx: Vec<u8>,
    #[allow(dead_code)]
    pub(crate) vocab: Vocab,
}

impl std::fmt::Debug for ModelBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelBundle")
            .field("detector_onnx_len", &self.detector_onnx.len())
            .field(
                "recognizer_vertical_onnx_len",
                &self.recognizer_vertical_onnx.len(),
            )
            .field(
                "recognizer_horizontal_onnx_len",
                &self.recognizer_horizontal_onnx.len(),
            )
            .finish_non_exhaustive()
    }
}

impl ModelBundle {
    /// Reads the four required files once from `dir`, optionally verifies their pinned
    /// official SHA-256 digests, and parses/validates `vocab.json`.
    pub(crate) fn from_dir(dir: &Path, verify_sha256: bool) -> Result<Self, OronoError> {
        Self::from_dir_with_checksums(dir, verify_sha256, &OFFICIAL_CHECKSUMS)
    }

    /// Validates in-memory model bytes with optional official SHA-256 verification and
    /// parses/validates `vocab.json`.
    pub(crate) fn from_bytes(
        bundle: ModelBytes<'_>,
        verify_sha256: bool,
    ) -> Result<Self, OronoError> {
        Self::from_bytes_with_checksums(bundle, verify_sha256, &OFFICIAL_CHECKSUMS)
    }

    /// Internal testable helper allowing custom expected checksums without 22 MB fixtures.
    pub(crate) fn from_dir_with_checksums(
        dir: &Path,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
    ) -> Result<Self, OronoError> {
        let detector_onnx = read_required_file(dir, DETECTOR_FILENAME)?;
        let recognizer_vertical_onnx = read_required_file(dir, RECOGNIZER_VERTICAL_FILENAME)?;
        let recognizer_horizontal_onnx = read_required_file(dir, RECOGNIZER_HORIZONTAL_FILENAME)?;
        let vocab_json = read_required_file(dir, VOCAB_FILENAME)?;

        verify_all_and_parse(
            ModelBytes {
                detector_onnx: &detector_onnx,
                recognizer_vertical_onnx: &recognizer_vertical_onnx,
                recognizer_horizontal_onnx: &recognizer_horizontal_onnx,
                vocab_json: &vocab_json,
            },
            verify_sha256,
            expected,
        )
        .map(|vocab| Self {
            detector_onnx,
            recognizer_vertical_onnx,
            recognizer_horizontal_onnx,
            vocab,
        })
    }

    /// Internal testable helper for `from_bytes` with injectable expected checksums.
    pub(crate) fn from_bytes_with_checksums(
        bundle: ModelBytes<'_>,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
    ) -> Result<Self, OronoError> {
        let vocab = verify_all_and_parse(bundle, verify_sha256, expected)?;
        Ok(Self {
            detector_onnx: bundle.detector_onnx.to_vec(),
            recognizer_vertical_onnx: bundle.recognizer_vertical_onnx.to_vec(),
            recognizer_horizontal_onnx: bundle.recognizer_horizontal_onnx.to_vec(),
            vocab,
        })
    }
}

fn read_required_file(dir: &Path, filename: &str) -> Result<Vec<u8>, OronoError> {
    let path = dir.join(filename);
    fs::read(&path).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            OronoError::MissingModelFile(path)
        } else {
            OronoError::io("reading model file", path, err)
        }
    })
}

fn verify_all_and_parse(
    bundle: ModelBytes<'_>,
    verify_sha256: bool,
    expected: &ExpectedChecksums<'_>,
) -> Result<Vocab, OronoError> {
    if verify_sha256 {
        verify_digest(
            DETECTOR_FILENAME,
            bundle.detector_onnx,
            expected.detector_onnx,
        )?;
        verify_digest(
            RECOGNIZER_VERTICAL_FILENAME,
            bundle.recognizer_vertical_onnx,
            expected.recognizer_vertical_onnx,
        )?;
        verify_digest(
            RECOGNIZER_HORIZONTAL_FILENAME,
            bundle.recognizer_horizontal_onnx,
            expected.recognizer_horizontal_onnx,
        )?;
        verify_digest(VOCAB_FILENAME, bundle.vocab_json, expected.vocab_json)?;
    }

    Vocab::from_json_bytes(bundle.vocab_json)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::backend::VOCAB_SIZE;
    use crate::manifest::sha256_hex;

    static UNIT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct UnitTempDir(PathBuf);

    impl UnitTempDir {
        fn new(prefix: &str) -> Self {
            let id = UNIT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "orono_tiny_loader_{prefix}_{}_{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create unit temp dir");
            Self(path)
        }
    }

    impl Drop for UnitTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn synthetic_vocab_bytes() -> Vec<u8> {
        let mut entries = Vec::with_capacity(VOCAB_SIZE);
        entries.push(String::new());
        entries.push("𡸴".to_string());
        for i in 2..VOCAB_SIZE {
            entries.push(format!("v{i}"));
        }
        serde_json::to_vec(&entries).unwrap()
    }

    #[test]
    fn from_dir_and_from_bytes_succeed_when_digests_match() {
        let det = b"synthetic-koume-bytes";
        let rec_v = b"synthetic-kib-v-bytes";
        let rec_h = b"synthetic-kib-h-bytes";
        let vocab_bytes = synthetic_vocab_bytes();

        let det_hash = sha256_hex(det);
        let rec_v_hash = sha256_hex(rec_v);
        let rec_h_hash = sha256_hex(rec_h);
        let vocab_hash = sha256_hex(&vocab_bytes);
        let expected = ExpectedChecksums {
            detector_onnx: &det_hash,
            recognizer_vertical_onnx: &rec_v_hash,
            recognizer_horizontal_onnx: &rec_h_hash,
            vocab_json: &vocab_hash,
        };

        let dir = UnitTempDir::new("ok");
        fs::write(dir.0.join(DETECTOR_FILENAME), det).unwrap();
        fs::write(dir.0.join(RECOGNIZER_VERTICAL_FILENAME), rec_v).unwrap();
        fs::write(dir.0.join(RECOGNIZER_HORIZONTAL_FILENAME), rec_h).unwrap();
        fs::write(dir.0.join(VOCAB_FILENAME), &vocab_bytes).unwrap();

        let loaded_dir = ModelBundle::from_dir_with_checksums(&dir.0, true, &expected)
            .expect("from_dir must pass with matching checksums");
        assert_eq!(loaded_dir.detector_onnx, det);
        assert_eq!(loaded_dir.recognizer_vertical_onnx, rec_v);
        assert_eq!(loaded_dir.recognizer_horizontal_onnx, rec_h);
        assert_eq!(loaded_dir.vocab.len(), VOCAB_SIZE);
        assert_eq!(loaded_dir.vocab.get(0), Some(""));
        assert_eq!(loaded_dir.vocab.get(1), Some("𡸴"));

        let loaded_bytes = ModelBundle::from_bytes_with_checksums(
            ModelBytes {
                detector_onnx: det,
                recognizer_vertical_onnx: rec_v,
                recognizer_horizontal_onnx: rec_h,
                vocab_json: &vocab_bytes,
            },
            true,
            &expected,
        )
        .expect("from_bytes must pass with matching checksums");
        assert_eq!(loaded_bytes.vocab, loaded_dir.vocab);
    }

    #[test]
    fn checksum_mismatch_identifies_exact_tampered_file_for_all_four_assets() {
        let det = b"d1";
        let rec_v = b"v1";
        let rec_h = b"h1";
        let vocab_bytes = synthetic_vocab_bytes();

        let det_hash = sha256_hex(det);
        let rec_v_hash = sha256_hex(rec_v);
        let rec_h_hash = sha256_hex(rec_h);
        let vocab_hash = sha256_hex(&vocab_bytes);
        let expected = ExpectedChecksums {
            detector_onnx: &det_hash,
            recognizer_vertical_onnx: &rec_v_hash,
            recognizer_horizontal_onnx: &rec_h_hash,
            vocab_json: &vocab_hash,
        };

        let cases: [(&str, ModelBytes<'_>); 4] = [
            (
                DETECTOR_FILENAME,
                ModelBytes {
                    detector_onnx: b"dX",
                    recognizer_vertical_onnx: rec_v,
                    recognizer_horizontal_onnx: rec_h,
                    vocab_json: &vocab_bytes,
                },
            ),
            (
                RECOGNIZER_VERTICAL_FILENAME,
                ModelBytes {
                    detector_onnx: det,
                    recognizer_vertical_onnx: b"vX",
                    recognizer_horizontal_onnx: rec_h,
                    vocab_json: &vocab_bytes,
                },
            ),
            (
                RECOGNIZER_HORIZONTAL_FILENAME,
                ModelBytes {
                    detector_onnx: det,
                    recognizer_vertical_onnx: rec_v,
                    recognizer_horizontal_onnx: b"hX",
                    vocab_json: &vocab_bytes,
                },
            ),
            (
                VOCAB_FILENAME,
                ModelBytes {
                    detector_onnx: det,
                    recognizer_vertical_onnx: rec_v,
                    recognizer_horizontal_onnx: rec_h,
                    vocab_json: b"[]",
                },
            ),
        ];

        for (expected_file, bundle) in cases {
            let err = ModelBundle::from_bytes_with_checksums(bundle, true, &expected).unwrap_err();
            match err {
                OronoError::ChecksumMismatch { file, .. } => assert_eq!(file, expected_file),
                other => panic!("expected ChecksumMismatch for {expected_file}, got {other:?}"),
            }
        }
    }
}
