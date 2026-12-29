use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::error::OronoError;
use crate::manifest::{
    verify_digest, AssetByteLimits, ExpectedChecksums, DETECTOR_FILENAME, DETECTOR_MAX_BYTES,
    OFFICIAL_CHECKSUMS, RECOGNIZER_HORIZONTAL_FILENAME, RECOGNIZER_MAX_BYTES,
    RECOGNIZER_VERTICAL_FILENAME, VOCAB_FILENAME, VOCAB_MAX_BYTES,
};
use crate::types::ModelBytes;
use crate::vocab::Vocab;

/// Loaded and verified Orono Tiny model weights and CTC vocabulary.
#[derive(Clone)]
pub(crate) struct ModelBundle<'a> {
    #[allow(dead_code)]
    pub(crate) detector_onnx: Cow<'a, [u8]>,
    #[allow(dead_code)]
    pub(crate) recognizer_vertical_onnx: Cow<'a, [u8]>,
    #[allow(dead_code)]
    pub(crate) recognizer_horizontal_onnx: Cow<'a, [u8]>,
    #[allow(dead_code)]
    pub(crate) vocab: Vocab,
}

impl std::fmt::Debug for ModelBundle<'_> {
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

impl<'a> ModelBundle<'a> {
    /// Reads the four required files once from `dir`, optionally verifies their pinned
    /// official SHA-256 digests, and parses/validates `vocab.json`.
    pub(crate) fn from_dir(
        dir: &Path,
        verify_sha256: bool,
    ) -> Result<ModelBundle<'static>, OronoError> {
        Self::from_dir_with_checksums(dir, verify_sha256, &OFFICIAL_CHECKSUMS)
    }

    /// Validates in-memory model bytes with optional official SHA-256 verification and
    /// parses/validates `vocab.json`.
    pub(crate) fn from_bytes(
        bundle: ModelBytes<'a>,
        verify_sha256: bool,
    ) -> Result<Self, OronoError> {
        Self::from_bytes_with_checksums(bundle, verify_sha256, &OFFICIAL_CHECKSUMS)
    }

    /// Internal testable helper allowing custom expected checksums without 22 MB fixtures.
    pub(crate) fn from_dir_with_checksums(
        dir: &Path,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
    ) -> Result<ModelBundle<'static>, OronoError> {
        Self::from_dir_with_reader(dir, verify_sha256, expected, read_required_file)
    }

    /// Reads each file through `read` exactly once; tests inject a counting reader.
    pub(crate) fn from_dir_with_reader(
        dir: &Path,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
        mut read: impl FnMut(&Path, &str, u64) -> Result<Vec<u8>, OronoError>,
    ) -> Result<ModelBundle<'static>, OronoError> {
        let detector_onnx = read(dir, DETECTOR_FILENAME, DETECTOR_MAX_BYTES)?;
        let recognizer_vertical_onnx =
            read(dir, RECOGNIZER_VERTICAL_FILENAME, RECOGNIZER_MAX_BYTES)?;
        let recognizer_horizontal_onnx =
            read(dir, RECOGNIZER_HORIZONTAL_FILENAME, RECOGNIZER_MAX_BYTES)?;
        let vocab_json = read(dir, VOCAB_FILENAME, VOCAB_MAX_BYTES)?;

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
        .map(|vocab| ModelBundle {
            detector_onnx: Cow::Owned(detector_onnx),
            recognizer_vertical_onnx: Cow::Owned(recognizer_vertical_onnx),
            recognizer_horizontal_onnx: Cow::Owned(recognizer_horizontal_onnx),
            vocab,
        })
    }

    /// Internal testable helper for `from_bytes` with injectable expected checksums.
    pub(crate) fn from_bytes_with_checksums(
        bundle: ModelBytes<'a>,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
    ) -> Result<Self, OronoError> {
        Self::from_bytes_with_checksums_and_limits(
            bundle,
            verify_sha256,
            expected,
            AssetByteLimits::OFFICIAL,
        )
    }

    /// Internal testable helper for `from_bytes` with injectable checksums and size limits.
    pub(crate) fn from_bytes_with_checksums_and_limits(
        bundle: ModelBytes<'a>,
        verify_sha256: bool,
        expected: &ExpectedChecksums<'_>,
        limits: AssetByteLimits,
    ) -> Result<Self, OronoError> {
        let vocab = verify_all_and_parse_with_limits(bundle, verify_sha256, expected, limits)?;
        Ok(Self {
            detector_onnx: Cow::Borrowed(bundle.detector_onnx),
            recognizer_vertical_onnx: Cow::Borrowed(bundle.recognizer_vertical_onnx),
            recognizer_horizontal_onnx: Cow::Borrowed(bundle.recognizer_horizontal_onnx),
            vocab,
        })
    }
}

/// Symlinks are followed, so the checks apply to the link target. The type and size checks
/// run before `open` because opening a FIFO blocks until a writer appears. A FIFO swapped in
/// between the check and `open` can still block; closing that window needs `O_NONBLOCK`,
/// which would require libc in the default build.
fn read_required_file(dir: &Path, filename: &str, max_bytes: u64) -> Result<Vec<u8>, OronoError> {
    let path = dir.join(filename);
    let metadata = fs::metadata(&path).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            OronoError::MissingModelFile(path.clone())
        } else {
            OronoError::io("reading model file", path.clone(), err)
        }
    })?;
    if !metadata.is_file() {
        return Err(OronoError::io(
            "reading model file",
            path,
            io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(size_limit_error(&path, max_bytes));
    }
    let file = File::open(&path).map_err(|err| OronoError::io("reading model file", &path, err))?;
    // The metadata size was already checked against `max_bytes`, so it is a
    // safe capacity hint that avoids repeated reallocations of a multi-MB model.
    read_capped_with_capacity(file, &path, max_bytes, metadata.len())
}

/// Reads at most `max_bytes + 1` bytes so a file that grows after the metadata check
/// is still rejected without buffering its full contents.
#[cfg(test)]
fn read_capped<R: Read>(reader: R, path: &Path, max_bytes: u64) -> Result<Vec<u8>, OronoError> {
    read_capped_with_capacity(reader, path, max_bytes, 0)
}

fn read_capped_with_capacity<R: Read>(
    reader: R,
    path: &Path,
    max_bytes: u64,
    capacity: u64,
) -> Result<Vec<u8>, OronoError> {
    let initial = capacity.min(max_bytes).min(usize::MAX as u64) as usize;
    let mut bytes = Vec::with_capacity(initial);
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| OronoError::io("reading model file", path, err))?;
    if bytes.len() as u64 > max_bytes {
        return Err(size_limit_error(path, max_bytes));
    }
    Ok(bytes)
}

/// A size-limit violation is a content problem, not an I/O failure, so it is
/// classified as [`OronoError::ModelFormat`] on every loading path. That keeps
/// `from_pretrained`'s recovery decision consistent: a too-large cached asset is
/// re-downloaded instead of failing every run with an unrecoverable `Io` error.
fn size_limit_error(path: &Path, max_bytes: u64) -> OronoError {
    OronoError::ModelFormat {
        file: path.display().to_string(),
        reason: format!("file exceeds the {max_bytes}-byte limit"),
    }
}

fn check_onnx_not_empty(file: &str, bytes: &[u8]) -> Result<(), OronoError> {
    if bytes.is_empty() {
        return Err(OronoError::ModelFormat {
            file: file.to_string(),
            reason: "file is empty".to_string(),
        });
    }
    Ok(())
}

fn check_asset_size(file: &str, bytes: &[u8], max_bytes: u64) -> Result<(), OronoError> {
    if bytes.len() as u64 > max_bytes {
        return Err(OronoError::ModelFormat {
            file: file.to_string(),
            reason: format!(
                "file is {} bytes, exceeding the {max_bytes}-byte limit",
                bytes.len()
            ),
        });
    }
    Ok(())
}

fn verify_all_and_parse(
    bundle: ModelBytes<'_>,
    verify_sha256: bool,
    expected: &ExpectedChecksums<'_>,
) -> Result<Vocab, OronoError> {
    verify_all_and_parse_with_limits(bundle, verify_sha256, expected, AssetByteLimits::OFFICIAL)
}

fn verify_all_and_parse_with_limits(
    bundle: ModelBytes<'_>,
    verify_sha256: bool,
    expected: &ExpectedChecksums<'_>,
    limits: AssetByteLimits,
) -> Result<Vocab, OronoError> {
    // Size limits run first, before hashing or parsing, so an oversized buffer cannot
    // force CPU or memory work proportional to its length. A zero-byte ONNX passes this
    // check and still fails the empty check below with the existing `file is empty` reason.
    check_asset_size(
        DETECTOR_FILENAME,
        bundle.detector_onnx,
        limits.detector_onnx,
    )?;
    check_asset_size(
        RECOGNIZER_VERTICAL_FILENAME,
        bundle.recognizer_vertical_onnx,
        limits.recognizer_onnx,
    )?;
    check_asset_size(
        RECOGNIZER_HORIZONTAL_FILENAME,
        bundle.recognizer_horizontal_onnx,
        limits.recognizer_onnx,
    )?;
    check_asset_size(VOCAB_FILENAME, bundle.vocab_json, limits.vocab_json)?;

    // Runs even with verify_sha256=false so an empty or truncated-to-nothing file is not
    // reported later as a backend failure. ONNX has no magic bytes, so this does not prove
    // the file is a valid model.
    check_onnx_not_empty(DETECTOR_FILENAME, bundle.detector_onnx)?;
    check_onnx_not_empty(
        RECOGNIZER_VERTICAL_FILENAME,
        bundle.recognizer_vertical_onnx,
    )?;
    check_onnx_not_empty(
        RECOGNIZER_HORIZONTAL_FILENAME,
        bundle.recognizer_horizontal_onnx,
    )?;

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
    use std::time::Duration;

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
        assert_eq!(loaded_dir.detector_onnx.as_ref(), &det[..]);
        assert_eq!(loaded_dir.recognizer_vertical_onnx.as_ref(), &rec_v[..]);
        assert_eq!(loaded_dir.recognizer_horizontal_onnx.as_ref(), &rec_h[..]);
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
    fn from_dir_reads_each_file_exactly_once_and_verifies() {
        let det = b"d";
        let rec_v = b"v";
        let rec_h = b"h";
        let vocab_bytes = synthetic_vocab_bytes();
        let hashes = [
            sha256_hex(det),
            sha256_hex(rec_v),
            sha256_hex(rec_h),
            sha256_hex(&vocab_bytes),
        ];
        let expected = ExpectedChecksums {
            detector_onnx: &hashes[0],
            recognizer_vertical_onnx: &hashes[1],
            recognizer_horizontal_onnx: &hashes[2],
            vocab_json: &hashes[3],
        };
        let mut reads: Vec<String> = Vec::new();
        let bundle = ModelBundle::from_dir_with_reader(
            Path::new("unused"),
            true,
            &expected,
            |_, name, _| {
                reads.push(name.to_string());
                Ok(match name {
                    DETECTOR_FILENAME => det.to_vec(),
                    RECOGNIZER_VERTICAL_FILENAME => rec_v.to_vec(),
                    RECOGNIZER_HORIZONTAL_FILENAME => rec_h.to_vec(),
                    _ => vocab_bytes.clone(),
                })
            },
        )
        .expect("load with counting reader");
        assert_eq!(bundle.detector_onnx.as_ref(), det);
        reads.sort();
        let mut want = vec![
            DETECTOR_FILENAME,
            RECOGNIZER_VERTICAL_FILENAME,
            RECOGNIZER_HORIZONTAL_FILENAME,
            VOCAB_FILENAME,
        ];
        want.sort();
        assert_eq!(reads, want);
    }

    #[test]
    fn from_bytes_borrows_instead_of_copying() {
        let vocab_bytes = synthetic_vocab_bytes();
        let det = b"d";
        let bundle = ModelBundle::from_bytes(
            ModelBytes {
                detector_onnx: det,
                recognizer_vertical_onnx: b"v",
                recognizer_horizontal_onnx: b"h",
                vocab_json: &vocab_bytes,
            },
            false,
        )
        .unwrap();
        assert!(matches!(bundle.detector_onnx, Cow::Borrowed(_)));
        assert!(std::ptr::eq(bundle.detector_onnx.as_ptr(), det.as_ptr()));
    }

    #[test]
    fn empty_onnx_is_model_format_error_even_without_verification() {
        let vocab_bytes = synthetic_vocab_bytes();
        let dir = UnitTempDir::new("empty");
        fs::write(dir.0.join(DETECTOR_FILENAME), b"").unwrap();
        fs::write(dir.0.join(RECOGNIZER_VERTICAL_FILENAME), b"x").unwrap();
        fs::write(dir.0.join(RECOGNIZER_HORIZONTAL_FILENAME), b"x").unwrap();
        fs::write(dir.0.join(VOCAB_FILENAME), &vocab_bytes).unwrap();

        let err = ModelBundle::from_dir(&dir.0, false).unwrap_err();
        match err {
            OronoError::ModelFormat { file, .. } => assert_eq!(file, DETECTOR_FILENAME),
            other => panic!("expected ModelFormat, got {other:?}"),
        }

        let err = ModelBundle::from_bytes(
            ModelBytes {
                detector_onnx: b"x",
                recognizer_vertical_onnx: b"x",
                recognizer_horizontal_onnx: b"",
                vocab_json: &vocab_bytes,
            },
            false,
        )
        .unwrap_err();
        match err {
            OronoError::ModelFormat { file, reason } => {
                assert_eq!(file, RECOGNIZER_HORIZONTAL_FILENAME);
                assert_eq!(reason, "file is empty");
            }
            other => panic!("expected ModelFormat, got {other:?}"),
        }
    }

    fn limits_with(asset: &str, max_bytes: u64) -> AssetByteLimits {
        let mut limits = AssetByteLimits {
            detector_onnx: u64::MAX,
            recognizer_onnx: u64::MAX,
            vocab_json: u64::MAX,
        };
        match asset {
            DETECTOR_FILENAME => limits.detector_onnx = max_bytes,
            RECOGNIZER_VERTICAL_FILENAME | RECOGNIZER_HORIZONTAL_FILENAME => {
                limits.recognizer_onnx = max_bytes
            }
            VOCAB_FILENAME => limits.vocab_json = max_bytes,
            other => panic!("unexpected asset {other}"),
        }
        limits
    }

    fn bundle_fields<'a>(
        asset: &str,
        target: &'a [u8],
        base_det: &'a [u8],
        base_rec_v: &'a [u8],
        base_rec_h: &'a [u8],
        valid_vocab: &'a [u8],
    ) -> ModelBytes<'a> {
        match asset {
            DETECTOR_FILENAME => ModelBytes {
                detector_onnx: target,
                recognizer_vertical_onnx: base_rec_v,
                recognizer_horizontal_onnx: base_rec_h,
                vocab_json: valid_vocab,
            },
            RECOGNIZER_VERTICAL_FILENAME => ModelBytes {
                detector_onnx: base_det,
                recognizer_vertical_onnx: target,
                recognizer_horizontal_onnx: base_rec_h,
                vocab_json: valid_vocab,
            },
            RECOGNIZER_HORIZONTAL_FILENAME => ModelBytes {
                detector_onnx: base_det,
                recognizer_vertical_onnx: base_rec_v,
                recognizer_horizontal_onnx: target,
                vocab_json: valid_vocab,
            },
            VOCAB_FILENAME => ModelBytes {
                detector_onnx: base_det,
                recognizer_vertical_onnx: base_rec_v,
                recognizer_horizontal_onnx: base_rec_h,
                vocab_json: target,
            },
            other => panic!("unexpected asset {other}"),
        }
    }

    #[test]
    fn from_bytes_enforces_size_boundary_for_all_four_assets() {
        let base_det = b"det".to_vec();
        let base_rec_v = b"rec-v".to_vec();
        let base_rec_h = b"rec-h".to_vec();
        let valid_vocab = synthetic_vocab_bytes();

        for asset in [
            DETECTOR_FILENAME,
            RECOGNIZER_VERTICAL_FILENAME,
            RECOGNIZER_HORIZONTAL_FILENAME,
            VOCAB_FILENAME,
        ] {
            let target_exact = if asset == VOCAB_FILENAME {
                valid_vocab.clone()
            } else {
                vec![b'x'; 24]
            };
            let limit = target_exact.len() as u64;
            let exact = bundle_fields(
                asset,
                &target_exact,
                &base_det,
                &base_rec_v,
                &base_rec_h,
                &valid_vocab,
            );
            let hashes = [
                sha256_hex(exact.detector_onnx),
                sha256_hex(exact.recognizer_vertical_onnx),
                sha256_hex(exact.recognizer_horizontal_onnx),
                sha256_hex(exact.vocab_json),
            ];
            let expected = ExpectedChecksums {
                detector_onnx: &hashes[0],
                recognizer_vertical_onnx: &hashes[1],
                recognizer_horizontal_onnx: &hashes[2],
                vocab_json: &hashes[3],
            };

            for verify_sha256 in [true, false] {
                ModelBundle::from_bytes_with_checksums_and_limits(
                    exact,
                    verify_sha256,
                    &expected,
                    limits_with(asset, limit),
                )
                .unwrap_or_else(|err| {
                    panic!(
                        "{asset} at exact limit must be accepted (verify={verify_sha256}): {err:?}"
                    )
                });
            }

            // Append an invalid-JSON byte for vocab so reaching the parser would produce
            // InvalidVocab instead of ModelFormat. The expected hashes are those of the
            // exact bundle, so reaching SHA-256 verification first would produce
            // ChecksumMismatch; getting ModelFormat proves the size check runs earlier.
            let mut target_over = target_exact.clone();
            target_over.push(b'x');
            let over = bundle_fields(
                asset,
                &target_over,
                &base_det,
                &base_rec_v,
                &base_rec_h,
                &valid_vocab,
            );
            for verify_sha256 in [true, false] {
                let err = ModelBundle::from_bytes_with_checksums_and_limits(
                    over,
                    verify_sha256,
                    &expected,
                    limits_with(asset, limit),
                )
                .unwrap_err();
                match err {
                    OronoError::ModelFormat { file, reason } => {
                        assert_eq!(file, asset);
                        assert!(
                            reason.contains(&format!("{limit}-byte limit")),
                            "reason must mention the limit for {asset}: {reason}"
                        );
                    }
                    other => panic!(
                        "expected ModelFormat for oversized {asset} (verify={verify_sha256}), got {other:?}"
                    ),
                }
            }
        }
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

    fn assert_io_kind(err: OronoError, expected: io::ErrorKind) {
        match err {
            OronoError::Io { source, .. } => assert_eq!(source.kind(), expected),
            other => panic!("expected Io error, got {other:?}"),
        }
    }

    #[test]
    fn read_capped_accepts_exactly_the_limit() {
        let bytes = read_capped(&[7u8; 16][..], Path::new("model.onnx"), 16)
            .expect("a file of exactly the limit must be accepted");
        assert_eq!(bytes.len(), 16);
    }

    #[test]
    fn read_capped_rejects_one_byte_past_the_limit() {
        let err = read_capped(&[7u8; 17][..], Path::new("model.onnx"), 16).unwrap_err();
        assert!(matches!(err, OronoError::ModelFormat { .. }), "{err:?}");
    }

    #[test]
    fn read_required_file_enforces_size_boundary() {
        let dir = UnitTempDir::new("boundary");
        fs::write(dir.0.join(VOCAB_FILENAME), [1u8; 16]).unwrap();

        let bytes = read_required_file(&dir.0, VOCAB_FILENAME, 16).expect("limit is inclusive");
        assert_eq!(bytes.len(), 16);

        let err = read_required_file(&dir.0, VOCAB_FILENAME, 15).unwrap_err();
        assert!(matches!(err, OronoError::ModelFormat { .. }), "{err:?}");
    }

    #[test]
    fn read_required_file_rejects_directory() {
        let dir = UnitTempDir::new("dir");
        fs::create_dir(dir.0.join(DETECTOR_FILENAME)).unwrap();
        let err = read_required_file(&dir.0, DETECTOR_FILENAME, 16).unwrap_err();
        assert_io_kind(err, io::ErrorKind::InvalidInput);
    }

    #[test]
    fn read_required_file_reports_missing_file() {
        let dir = UnitTempDir::new("missing");
        let err = read_required_file(&dir.0, DETECTOR_FILENAME, 16).unwrap_err();
        assert!(matches!(err, OronoError::MissingModelFile(_)));
    }

    #[cfg(unix)]
    #[test]
    fn read_required_file_follows_symlink_to_regular_file() {
        let dir = UnitTempDir::new("symlink_ok");
        let target = dir.0.join("real.bin");
        fs::write(&target, b"abc").unwrap();
        std::os::unix::fs::symlink(&target, dir.0.join(VOCAB_FILENAME)).unwrap();
        assert_eq!(
            read_required_file(&dir.0, VOCAB_FILENAME, 16).unwrap(),
            b"abc"
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_required_file_rejects_symlink_to_directory() {
        let dir = UnitTempDir::new("symlink_dir");
        let target = dir.0.join("subdir");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, dir.0.join(VOCAB_FILENAME)).unwrap();
        let err = read_required_file(&dir.0, VOCAB_FILENAME, 16).unwrap_err();
        assert_io_kind(err, io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn read_required_file_rejects_fifo_without_blocking() {
        let dir = UnitTempDir::new("fifo");
        let fifo = dir.0.join(DETECTOR_FILENAME);
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(status.success());

        let (tx, rx) = std::sync::mpsc::channel();
        let dir_path = dir.0.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_required_file(&dir_path, DETECTOR_FILENAME, 16));
        });
        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("read_required_file must not block on a FIFO");
        assert_io_kind(result.unwrap_err(), io::ErrorKind::InvalidInput);
    }
}
