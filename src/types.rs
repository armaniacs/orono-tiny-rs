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
