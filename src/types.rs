/// Writing direction of a detected or recognized Japanese text line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// Vertical Japanese text (top-to-bottom).
    Vertical,
    /// Horizontal text (left-to-right).
    Horizontal,
}

/// Geometry and score for a single text line produced by the Koume detector.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedLine {
    /// Minimum-area rotated quadrilateral corners in original image coordinates,
    /// ordered clockwise starting from the edge most aligned with `+x`.
    pub quad: [[f32; 2]; 4],
    /// Approximated PSE contour polygon vertices in original image coordinates.
    pub polygon: Vec<[f32; 2]>,
    /// Detected writing direction.
    pub orientation: Orientation,
    /// Mean sigmoid foreground probability over the PSE region in `[0.0, 1.0]`.
    pub detection_score: f32,
}

/// A detected and recognized text line returned by [`crate::OronoOcr`].
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    /// Decoded text string (CTC greedy decode).
    pub text: String,
    /// Writing direction used for recognition.
    pub orientation: Orientation,
    /// Rotated quadrilateral corners in original image coordinates.
    pub quad: [[f32; 2]; 4],
    /// Approximated PSE contour polygon vertices in original image coordinates.
    pub polygon: Vec<[f32; 2]>,
    /// Mean sigmoid foreground probability over the PSE region in `[0.0, 1.0]`.
    pub detection_score: f32,
    /// Mean softmax probability over retained non-blank CTC frames in `[0.0, 1.0]`.
    pub recognition_confidence: f32,
}

/// In-memory byte slices for the four required Orono Tiny model assets.
#[derive(Clone, Copy)]
pub struct ModelBytes<'a> {
    /// `koume_int8_light.onnx` bytes.
    pub detector_onnx: &'a [u8],
    /// `kibinago_v_int8.onnx` bytes.
    pub recognizer_vertical_onnx: &'a [u8],
    /// `kibinago_h_int8.onnx` bytes.
    pub recognizer_horizontal_onnx: &'a [u8],
    /// `vocab.json` bytes (8,708 entries, index 0 = CTC blank `""`).
    pub vocab_json: &'a [u8],
}

// Model blobs are tens of MB; printing them would flood logs and panics.
impl std::fmt::Debug for ModelBytes<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelBytes")
            .field("detector_onnx_len", &self.detector_onnx.len())
            .field(
                "recognizer_vertical_onnx_len",
                &self.recognizer_vertical_onnx.len(),
            )
            .field(
                "recognizer_horizontal_onnx_len",
                &self.recognizer_horizontal_onnx.len(),
            )
            .field("vocab_json_len", &self.vocab_json.len())
            .finish()
    }
}

/// Internal capability flags derived from a [`RuntimeKind`] and compiled features.
///
/// This table is the single source of truth for whether a runtime is available
/// in this build and which `OronoConfig` options apply to it; configuration
/// validation and the early constructor check read it. Backend construction
/// still needs `#[cfg(feature = ...)]` because each backend type only exists
/// under its feature, but those arms never re-implement availability or option
/// policy: a runtime without a constructor falls through to one
/// `UnsupportedRuntime` error. The unit test below pins `compiled` to the Cargo
/// features and is the tripwire for a new runtime variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuntimeCapabilities {
    /// Whether the runtime's Cargo feature is compiled into this build.
    pub(crate) compiled: bool,
    /// Whether `OronoConfig::intra_threads` applies to the runtime.
    pub(crate) intra_threads: bool,
    /// Whether `OronoConfig::plan_cache_capacity` applies to the runtime.
    pub(crate) plan_cache_capacity: bool,
    /// Whether `OronoConfig::detector_threads` applies to the runtime.
    pub(crate) detector_threads: bool,
}

impl RuntimeKind {
    /// Single source of truth for runtime feature support and option applicability.
    pub(crate) const fn capabilities(self) -> RuntimeCapabilities {
        match self {
            Self::Tract => RuntimeCapabilities {
                compiled: cfg!(feature = "tract"),
                intra_threads: false,
                plan_cache_capacity: true,
                detector_threads: true,
            },
            Self::Ort => RuntimeCapabilities {
                compiled: cfg!(feature = "ort"),
                intra_threads: true,
                plan_cache_capacity: false,
                detector_threads: false,
            },
        }
    }
}

/// Inference runtime backend selection.
///
/// New variants may be added in minor releases; match with a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RuntimeKind {
    /// Pure-Rust `tract-onnx` backend (requires Cargo feature `tract`).
    Tract,
    /// Native ONNX Runtime backend via `ort` (requires Cargo feature `ort`).
    Ort,
}

#[allow(clippy::derivable_impls)] // Default variant depends on enabled Cargo features.
impl Default for RuntimeKind {
    fn default() -> Self {
        #[cfg(all(not(feature = "tract"), feature = "ort"))]
        {
            Self::Ort
        }
        #[cfg(any(feature = "tract", not(feature = "ort")))]
        {
            Self::Tract
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_capabilities_match_compiled_features_and_option_support() {
        // Extend this list with every new `RuntimeKind`: the exhaustive match
        // then fails to compile until the capability table is decided.
        for runtime in [RuntimeKind::Tract, RuntimeKind::Ort] {
            let expected_compiled = match runtime {
                RuntimeKind::Tract => cfg!(feature = "tract"),
                RuntimeKind::Ort => cfg!(feature = "ort"),
            };
            assert_eq!(
                runtime.capabilities().compiled,
                expected_compiled,
                "{runtime:?}"
            );
        }

        let tract = RuntimeKind::Tract.capabilities();
        assert!(!tract.intra_threads);
        assert!(tract.plan_cache_capacity);
        assert!(tract.detector_threads);

        let ort = RuntimeKind::Ort.capabilities();
        assert!(ort.intra_threads);
        assert!(!ort.plan_cache_capacity);
        assert!(!ort.detector_threads);
    }
}
