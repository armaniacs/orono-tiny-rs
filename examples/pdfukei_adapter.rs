//! Reference adapter demonstrating how `pdfukei` can integrate `orono-tiny`
//! behind an optional Cargo feature without coupling `orono-tiny` to `pdfukei`.
//!
//! Run tests with:
//!   cargo test --example pdfukei_adapter
//! Run demo with:
//!   cargo run --example pdfukei_adapter

use image::DynamicImage;
use orono_tiny::{Orientation, OronoError, OronoOcr, TextLine};

/// Minimal mirror of `pdfukei`'s raw OCR line struct (for standalone compilation).
#[derive(Debug, Clone, PartialEq)]
pub struct OcrRawLine {
    pub text: String,
    pub confidence: f64,
    pub quad: [[f64; 2]; 4],
    pub polygon: Vec<[f64; 2]>,
    pub is_vertical: bool,
}

/// Minimal mirror of `pdfukei`'s pluggable OCR backend trait.
pub trait OcrBackend {
    fn warmup_once(&mut self, width: u32, height: u32) -> Result<(), OronoError>;
    fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<OcrRawLine>, OronoError>;
}

/// Thin conversion from [`orono_tiny::TextLine`] to `pdfukei`'s [`OcrRawLine`].
pub fn to_raw_line(line: &TextLine) -> OcrRawLine {
    OcrRawLine {
        text: line.text.clone(),
        confidence: f64::from(line.recognition_confidence),
        quad: line.quad.map(|[x, y]| [f64::from(x), f64::from(y)]),
        polygon: line
            .polygon
            .iter()
            .map(|&[x, y]| [f64::from(x), f64::from(y)])
            .collect(),
        is_vertical: line.orientation == Orientation::Vertical,
    }
}

/// Computes the shorter edge length of a 4-point rotated quadrilateral in pixels.
///
/// Useful for downstream ruby (furigana) heuristics: on vertical pages, ruby lines
/// detected by Koume typically have a short-side width `< 0.6 * median_line_width`.
pub fn quad_short_side(quad: &[[f64; 2]; 4]) -> f64 {
    let edge = |a: [f64; 2], b: [f64; 2]| -> f64 { (b[0] - a[0]).hypot(b[1] - a[1]) };
    let e0 = edge(quad[0], quad[1]);
    let e1 = edge(quad[1], quad[2]);
    e0.min(e1)
}

/// Internal runner seam so `OronoPdfukeiAdapter::warmup_once` can be unit-tested
/// without loading real ONNX models.
trait EngineRunner {
    fn warmup(&mut self) -> Result<(), OronoError>;
    fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<TextLine>, OronoError>;
}

impl EngineRunner for OronoOcr {
    fn warmup(&mut self) -> Result<(), OronoError> {
        OronoOcr::warmup(self)
    }

    fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<TextLine>, OronoError> {
        OronoOcr::recognize(self, image)
    }
}

/// Stateful adapter wrapping [`OronoOcr`] behind [`OcrBackend`].
///
/// Because Koume always resizes pages into a fixed `1024x1024` letterbox canvas,
/// `warmup_once(width, height)` intentionally ignores `width`/`height` and runs
/// [`OronoOcr::warmup`] only on the first call.
pub struct OronoPdfukeiAdapter<E = OronoOcr> {
    engine: E,
    warmed_up: bool,
}

impl<E> OronoPdfukeiAdapter<E> {
    pub fn new(engine: E) -> Self {
        Self {
            engine,
            warmed_up: false,
        }
    }

    pub fn is_warmed_up(&self) -> bool {
        self.warmed_up
    }
}

impl<E: EngineRunner> OcrBackend for OronoPdfukeiAdapter<E> {
    fn warmup_once(&mut self, _width: u32, _height: u32) -> Result<(), OronoError> {
        if !self.warmed_up {
            self.engine.warmup()?;
            self.warmed_up = true;
        }
        Ok(())
    }

    fn recognize(&mut self, image: &DynamicImage) -> Result<Vec<OcrRawLine>, OronoError> {
        let lines = self.engine.recognize(image)?;
        Ok(lines.iter().map(to_raw_line).collect())
    }
}

fn main() {
    let sample = TextLine {
        text: "縦書きテスト".to_string(),
        orientation: Orientation::Vertical,
        quad: [
            [1000.0, 120.0],
            [1044.0, 120.0],
            [1044.0, 420.0],
            [1000.0, 420.0],
        ],
        polygon: vec![
            [1000.0, 120.0],
            [1044.0, 120.0],
            [1044.0, 420.0],
            [1000.0, 420.0],
        ],
        detection_score: 0.96,
        recognition_confidence: 0.98,
    };
    let raw = to_raw_line(&sample);
    println!(
        "Converted TextLine -> OcrRawLine: text=`{}`, vertical={}, confidence={:.2}, short_side={:.1}px",
        raw.text,
        raw.is_vertical,
        raw.confidence,
        quad_short_side(&raw.quad)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubEngine {
        warmup_calls: usize,
        lines: Vec<TextLine>,
    }

    impl EngineRunner for StubEngine {
        fn warmup(&mut self) -> Result<(), OronoError> {
            self.warmup_calls += 1;
            Ok(())
        }

        fn recognize(&mut self, _image: &DynamicImage) -> Result<Vec<TextLine>, OronoError> {
            Ok(self.lines.clone())
        }
    }

    #[test]
    fn converts_vertical_and_horizontal_lines_without_data_loss() {
        let vertical = TextLine {
            text: "日本語縦書き".to_string(),
            orientation: Orientation::Vertical,
            quad: [
                [800.5, 100.25],
                [844.5, 100.25],
                [844.5, 500.75],
                [800.5, 500.75],
            ],
            polygon: vec![[800.5, 100.25], [844.5, 100.25], [844.5, 500.75]],
            detection_score: 0.95,
            recognition_confidence: 0.9125,
        };
        let horizontal = TextLine {
            text: "Horizontal Heading".to_string(),
            orientation: Orientation::Horizontal,
            quad: [[50.0, 40.0], [450.0, 40.0], [450.0, 76.0], [50.0, 76.0]],
            polygon: vec![[50.0, 40.0], [450.0, 40.0], [450.0, 76.0], [50.0, 76.0]],
            detection_score: 0.92,
            recognition_confidence: 0.875,
        };

        let raw_v = to_raw_line(&vertical);
        assert_eq!(raw_v.text, "日本語縦書き");
        assert!(raw_v.is_vertical);
        assert!((raw_v.confidence - 0.9125).abs() < 1e-6);
        assert_eq!(raw_v.quad[0], [800.5, 100.25]);
        assert_eq!(raw_v.polygon.len(), 3);
        assert!((quad_short_side(&raw_v.quad) - 44.0).abs() < 1e-6);

        let raw_h = to_raw_line(&horizontal);
        assert_eq!(raw_h.text, "Horizontal Heading");
        assert!(!raw_h.is_vertical);
        assert!((raw_h.confidence - 0.875).abs() < 1e-6);
        assert_eq!(raw_h.polygon.len(), 4);
        assert!((quad_short_side(&raw_h.quad) - 36.0).abs() < 1e-6);
    }

    #[test]
    fn boundary_values_empty_polygon_extreme_coords_and_zero_one_confidence() {
        let zero_conf = TextLine {
            text: String::new(),
            orientation: Orientation::Horizontal,
            quad: [[0.0, 0.0], [100_000.0, 0.0], [100_000.0, 1.0], [0.0, 1.0]],
            polygon: Vec::new(),
            detection_score: 0.0,
            recognition_confidence: 0.0,
        };
        let raw0 = to_raw_line(&zero_conf);
        assert!(raw0.polygon.is_empty());
        assert_eq!(raw0.confidence, 0.0);
        assert_eq!(raw0.quad[1][0], 100_000.0);

        let one_conf = TextLine {
            text: "完".to_string(),
            orientation: Orientation::Vertical,
            quad: [[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]],
            polygon: vec![[0.0, 0.0]],
            detection_score: 1.0,
            recognition_confidence: 1.0,
        };
        let raw1 = to_raw_line(&one_conf);
        assert_eq!(raw1.confidence, 1.0);
        assert_eq!(raw1.polygon.len(), 1);
    }

    #[test]
    fn warmup_once_ignores_page_dimensions_and_runs_only_once() {
        let stub = StubEngine {
            warmup_calls: 0,
            lines: vec![TextLine {
                text: "テスト".to_string(),
                orientation: Orientation::Vertical,
                quad: [[10.0, 10.0], [30.0, 10.0], [30.0, 90.0], [10.0, 90.0]],
                polygon: vec![],
                detection_score: 0.9,
                recognition_confidence: 0.95,
            }],
        };
        let mut adapter = OronoPdfukeiAdapter::new(stub);
        assert!(!adapter.is_warmed_up());

        adapter.warmup_once(1200, 1600).unwrap();
        adapter.warmup_once(2480, 3508).unwrap();
        adapter.warmup_once(800, 600).unwrap();
        assert!(adapter.is_warmed_up());
        assert_eq!(adapter.engine.warmup_calls, 1);

        let img = DynamicImage::new_rgb8(64, 64);
        let out = adapter.recognize(&img).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "テスト");
        assert!(out[0].is_vertical);
    }
}
