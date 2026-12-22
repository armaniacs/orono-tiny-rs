use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::error::OronoError;

/// Official Hugging Face repository hosting the Orono Tiny model bundle.
#[cfg(feature = "download")]
pub(crate) const OFFICIAL_HF_REPO: &str = "Mori-kamiyama/orono-tiny";

/// Pinned immutable Hugging Face commit revision matching [`OFFICIAL_CHECKSUMS`].
#[cfg(feature = "download")]
pub(crate) const OFFICIAL_HF_REVISION: &str = "c099dc2d03286baaf9605e90c12b2843df8b488c";

/// Official filename for the Koume INT8 line detector ONNX model.
pub(crate) const DETECTOR_FILENAME: &str = "koume_int8_light.onnx";
/// Official filename for the vertical Kibinago INT8 line recognizer ONNX model.
pub(crate) const RECOGNIZER_VERTICAL_FILENAME: &str = "kibinago_v_int8.onnx";
/// Official filename for the horizontal Kibinago INT8 line recognizer ONNX model.
pub(crate) const RECOGNIZER_HORIZONTAL_FILENAME: &str = "kibinago_h_int8.onnx";
/// Official filename for the CTC vocabulary JSON file.
pub(crate) const VOCAB_FILENAME: &str = "vocab.json";

/// Upper bound on the on-disk size of each asset, enforced before the file is read.
/// The current INT8 ONNX models are about 22 MB; the headroom absorbs future revisions
/// while still rejecting multi-GB files that would exhaust memory.
pub(crate) const DETECTOR_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// See [`DETECTOR_MAX_BYTES`].
pub(crate) const RECOGNIZER_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// See [`DETECTOR_MAX_BYTES`].
pub(crate) const VOCAB_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Per-asset byte limits shared by the loader and the downloader.
///
/// One table so a limit change cannot leave the download cap and the read cap
/// disagreeing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AssetByteLimits {
    pub(crate) detector_onnx: u64,
    pub(crate) recognizer_onnx: u64,
    pub(crate) vocab_json: u64,
}

impl AssetByteLimits {
    /// Limits matching the constants above.
    pub(crate) const OFFICIAL: Self = Self {
        detector_onnx: DETECTOR_MAX_BYTES,
        recognizer_onnx: RECOGNIZER_MAX_BYTES,
        vocab_json: VOCAB_MAX_BYTES,
    };

    /// Largest per-asset limit, for callers that take one cap.
    #[cfg(feature = "download")]
    pub(crate) const fn max_bytes(self) -> u64 {
        let mut max = self.detector_onnx;
        if self.recognizer_onnx > max {
            max = self.recognizer_onnx;
        }
        if self.vocab_json > max {
            max = self.vocab_json;
        }
        max
    }

    /// Limit for an official asset filename.
    #[cfg(feature = "download")]
    pub(crate) fn for_asset(self, filename: &str) -> Option<u64> {
        match filename {
            DETECTOR_FILENAME => Some(self.detector_onnx),
            RECOGNIZER_VERTICAL_FILENAME | RECOGNIZER_HORIZONTAL_FILENAME => {
                Some(self.recognizer_onnx)
            }
            VOCAB_FILENAME => Some(self.vocab_json),
            _ => None,
        }
    }
}

/// Expected lowercase hexadecimal SHA-256 digests for the four required Orono Tiny assets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExpectedChecksums<'a> {
    pub(crate) detector_onnx: &'a str,
    pub(crate) recognizer_vertical_onnx: &'a str,
    pub(crate) recognizer_horizontal_onnx: &'a str,
    pub(crate) vocab_json: &'a str,
}

/// Pinned SHA-256 digests from the official `Mori-kamiyama/orono-tiny` `manifest.json`.
pub(crate) const OFFICIAL_CHECKSUMS: ExpectedChecksums<'static> = ExpectedChecksums {
    detector_onnx: "a4ff316e1589d714961e9cab3c95c884ecc2a5765f5fad72c517ceaf92b6750e",
    recognizer_vertical_onnx: "fbfe4b4e2830350772d9c169083cddb530f8343672651c5fde6d7fea45d0ef94",
    recognizer_horizontal_onnx: "f64c19aed6794bbdde06f903adea7f34d7ea82177d957d68275e6237f7ae7cb6",
    vocab_json: "14e1a00790f8665b46f05ed118340a22baa266490b63f48f75a1d9f311c4815e",
};

/// Single-source list of `(filename, expected_sha256)` pairs for all four required assets.
#[cfg(feature = "download")]
pub(crate) const OFFICIAL_ASSETS: [(&str, &str); 4] = [
    (DETECTOR_FILENAME, OFFICIAL_CHECKSUMS.detector_onnx),
    (
        RECOGNIZER_VERTICAL_FILENAME,
        OFFICIAL_CHECKSUMS.recognizer_vertical_onnx,
    ),
    (
        RECOGNIZER_HORIZONTAL_FILENAME,
        OFFICIAL_CHECKSUMS.recognizer_horizontal_onnx,
    ),
    (VOCAB_FILENAME, OFFICIAL_CHECKSUMS.vocab_json),
];

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Verifies that `bytes` matches `expected_hex` (case-insensitive hexadecimal comparison).
pub(crate) fn verify_digest(
    file: &str,
    bytes: &[u8],
    expected_hex: &str,
) -> Result<(), OronoError> {
    let actual = sha256_hex(bytes);
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(OronoError::ChecksumMismatch {
            file: file.to_string(),
            expected: expected_hex.to_ascii_lowercase(),
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_known_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_digest_accepts_match_and_detects_single_byte_tamper() {
        let original = b"orono-tiny-model-bytes";
        let expected = sha256_hex(original);
        assert!(verify_digest(DETECTOR_FILENAME, original, &expected).is_ok());
        assert!(verify_digest(DETECTOR_FILENAME, original, &expected.to_uppercase()).is_ok());

        let mut tampered = original.to_vec();
        tampered[0] ^= 0x01;
        let err = verify_digest(DETECTOR_FILENAME, &tampered, &expected).unwrap_err();
        match err {
            OronoError::ChecksumMismatch {
                file,
                expected: exp,
                actual,
            } => {
                assert_eq!(file, DETECTOR_FILENAME);
                assert_eq!(exp, expected);
                assert_ne!(actual, expected);
                assert_eq!(actual.len(), 64);
            }
            other => panic!("expected ChecksumMismatch, got {other:?}"),
        }
    }

    // Pins the revision and the checksum set together: changing only one of them fails
    // here, so a revision bump cannot silently keep digests from another commit.
    #[cfg(feature = "download")]
    #[test]
    fn official_revision_and_checksums_are_pinned_together() {
        let joined = OFFICIAL_ASSETS
            .iter()
            .map(|(name, sha)| format!("{name}:{sha}"))
            .collect::<Vec<_>>()
            .join("\n");
        let fingerprint = sha256_hex(format!("{OFFICIAL_HF_REVISION}\n{joined}").as_bytes());
        assert_eq!(
            fingerprint,
            "bc1e5d33740b9f394b840a224c7b1c959db3bcc5ee5819b9ebb501b33b7237e2"
        );
    }

    #[test]
    fn official_checksums_are_valid_64_char_lowercase_hex() {
        for digest in [
            OFFICIAL_CHECKSUMS.detector_onnx,
            OFFICIAL_CHECKSUMS.recognizer_vertical_onnx,
            OFFICIAL_CHECKSUMS.recognizer_horizontal_onnx,
            OFFICIAL_CHECKSUMS.vocab_json,
        ] {
            assert_eq!(digest.len(), 64);
            assert!(digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        }
    }
}
