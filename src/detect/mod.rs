//! Koume line detection: letterbox preprocessing and PSE / contour / rotated-quad postprocessing.

mod contour;
mod letterbox;
mod pse;
mod rotated_quad;

use image::DynamicImage;

pub(crate) use letterbox::round_half_even;

use crate::backend::{run_detector_guarded, InferenceBackend, KOUME_INPUT_SIZE};
use crate::config::OronoConfig;
use crate::error::OronoError;
use crate::page::{PageDims, PreparedPage};
use crate::parallel::{default_worker_count, map_ordered};
use crate::types::{DetectedLine, Orientation};

/// Runs the full detection pipeline for one page image with validated dimensions.
pub(crate) fn detect_lines(
    backend: &dyn InferenceBackend,
    image: &DynamicImage,
    config: &OronoConfig,
    dims: PageDims,
) -> Result<Vec<DetectedLine>, OronoError> {
    if dims.width == 0 || dims.height == 0 {
        return Ok(Vec::new());
    }
    let page = PreparedPage::from_dynamic(image, dims)?;
    detect_lines_on_page(backend, &page, config)
}

/// Runs detection on a validated page prepared once for the page APIs.
pub(crate) fn detect_lines_on_page(
    backend: &dyn InferenceBackend,
    prepared: &PreparedPage<'_>,
    config: &OronoConfig,
) -> Result<Vec<DetectedLine>, OronoError> {
    let page = prepared.as_rgb_page();
    if page.width == 0 || page.height == 0 {
        return Ok(Vec::new());
    }
    let size = KOUME_INPUT_SIZE;
    let letterbox::DetectorInputs { x, valid, geometry } =
        letterbox::build_detector_inputs(page.data, page.width, page.height, size)?;

    // `x` is only needed by the inference call; dropping it before PSE keeps
    // its 3-plane f32 buffer out of the postprocessing peak.
    let logits = run_detector_guarded(backend, &x, &valid)?;
    drop(x);

    let regions = pse::expand_detector_logits(
        &logits,
        &valid,
        size,
        size,
        config.det_score_threshold,
        config.det_min_area,
    )?;
    // The detector map is no longer needed once the regions are traced.
    drop(logits);
    drop(valid);
    let (scale_x, scale_y) = (geometry.scale_x, geometry.scale_y);
    let (width, height) = (page.width, page.height);

    let lines: Vec<DetectedLine> = map_ordered(&regions, default_worker_count(), |region| {
        let polygon: Vec<[f32; 2]> = region
            .polygon
            .iter()
            .map(|p| [p[0] as f32, p[1] as f32])
            .collect();
        let bbox = [
            region.x0 as f32,
            region.y0 as f32,
            region.x1 as f32,
            region.y1 as f32,
        ];
        let canvas = rotated_quad::canvas_quad(&polygon, bbox);
        let Some((quad, horizontal)) =
            rotated_quad::page_quad(&canvas, scale_x, scale_y, width, height)
        else {
            return Ok(None);
        };
        let mapped: Vec<[f32; 2]> = polygon
            .iter()
            .map(|p| rotated_quad::map_points(&[*p], scale_x, scale_y, width, height)[0])
            .collect();
        Ok(Some(DetectedLine {
            quad,
            polygon: mapped,
            orientation: if horizontal {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            },
            detection_score: region.score,
        }))
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?
    .into_iter()
    .flatten()
    .collect();
    let lines = if config.exclude_ruby_lines {
        crate::ruby::retain_non_ruby(&lines)
    } else {
        lines
    };
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{DetectorLogits, RecognizerOutput};
    use crate::page::MAX_INPUT_SIDE;
    use crate::OronoOcr;

    const SIZE: usize = KOUME_INPUT_SIZE;

    /// Backend that returns a fixed `text_logits` map painted by the test.
    struct PaintedBackend {
        logits: Vec<f32>,
    }

    impl PaintedBackend {
        fn blank() -> Self {
            Self {
                logits: vec![-5.0; 2 * SIZE * SIZE],
            }
        }

        fn paint(&mut self, cells: impl IntoIterator<Item = (usize, usize)>, value: f32) {
            for (x, y) in cells {
                self.logits[y * SIZE + x] = value;
                self.logits[SIZE * SIZE + y * SIZE + x] = value;
            }
        }
    }

    impl InferenceBackend for PaintedBackend {
        fn run_detector(&self, _x: &[f32], _valid: &[bool]) -> Result<DetectorLogits, OronoError> {
            Ok(self.logits.clone().into())
        }

        fn run_recognizer(
            &self,
            _orientation: Orientation,
            _batch: usize,
            _frames: usize,
            _x: &[f32],
        ) -> Result<RecognizerOutput, OronoError> {
            Err(OronoError::Inference("not used".to_string()))
        }
    }

    #[test]
    fn detect_rejects_extreme_aspect_image_before_allocating() {
        let mut ocr = engine(PaintedBackend::blank());
        let image = DynamicImage::ImageLuma8(image::GrayImage::new(1, 1));
        assert!(ocr.detect(&image).is_ok());
        // 1x70000 exceeds the side limit but is only 70 KB as Luma8.
        let tall = DynamicImage::ImageLuma8(image::GrayImage::new(1, MAX_INPUT_SIDE + 1));
        assert!(matches!(
            ocr.detect(&tall),
            Err(OronoError::InputTooLarge { .. })
        ));
    }

    fn engine(backend: PaintedBackend) -> OronoOcr {
        OronoOcr::from_backend(Box::new(backend), OronoConfig::default()).unwrap()
    }

    fn engine_with_config(backend: PaintedBackend, config: OronoConfig) -> OronoOcr {
        OronoOcr::from_backend(Box::new(backend), config).unwrap()
    }

    fn painted_ruby_backend() -> PaintedBackend {
        let mut backend = PaintedBackend::blank();
        backend.paint(rect(100, 100, 120, 500), 5.0);
        backend.paint(rect(125, 120, 132, 220), 5.0);
        backend
    }

    #[test]
    fn exclude_ruby_lines_drops_adjacent_thin_line_only_when_enabled() {
        let image = DynamicImage::new_rgb8(1024, 1024);
        let mut default_ocr = engine(painted_ruby_backend());
        let default_lines = default_ocr.detect(&image).unwrap();
        assert_eq!(default_lines.len(), 2);

        let config = OronoConfig::default().with_exclude_ruby_lines(true);
        let mut filtered_ocr = engine_with_config(painted_ruby_backend(), config);
        let filtered_lines = filtered_ocr.detect(&image).unwrap();
        assert_eq!(filtered_lines.len(), 1);
        assert_eq!(filtered_lines[0].orientation, Orientation::Vertical);
    }

    fn rect(x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<(usize, usize)> {
        (y0..=y1)
            .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
            .collect()
    }

    #[test]
    fn mixed_vertical_and_horizontal_lines_keep_direction_and_stay_in_bounds() {
        let mut backend = PaintedBackend::blank();
        backend.paint(rect(100, 100, 120, 500), 5.0);
        backend.paint(rect(300, 600, 700, 620), 5.0);
        let mut ocr = engine(backend);
        let image = DynamicImage::new_rgb8(1024, 1024);
        let lines = ocr.detect(&image).unwrap();
        assert_eq!(lines.len(), 2);
        let vertical = lines
            .iter()
            .find(|l| l.orientation == Orientation::Vertical)
            .unwrap();
        let horizontal = lines
            .iter()
            .find(|l| l.orientation == Orientation::Horizontal)
            .unwrap();
        assert!(vertical
            .quad
            .iter()
            .all(|p| (99.0..=121.0).contains(&p[0]) && (99.0..=501.0).contains(&p[1])));
        assert!(horizontal
            .quad
            .iter()
            .all(|p| (299.0..=701.0).contains(&p[0]) && (599.0..=621.0).contains(&p[1])));
        assert!(vertical.detection_score > 0.99);
        for line in &lines {
            for p in line.quad.iter().chain(line.polygon.iter()) {
                assert!((0.0..=1023.0).contains(&p[0]) && (0.0..=1023.0).contains(&p[1]));
            }
        }
    }

    #[test]
    fn slanted_line_is_detected_as_horizontal() {
        let mut backend = PaintedBackend::blank();
        let cells = (200..800).flat_map(|x| {
            let top = 800 + (x - 200) / 6;
            (top..top + 12).map(move |y| (x, y))
        });
        backend.paint(cells, 5.0);
        let mut ocr = engine(backend);
        let lines = ocr.detect(&DynamicImage::new_rgb8(1024, 1024)).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].orientation, Orientation::Horizontal);
    }

    #[test]
    fn detections_are_mapped_back_through_the_letterbox_scale() {
        let mut backend = PaintedBackend::blank();
        backend.paint(rect(100, 100, 120, 500), 5.0);
        let mut ocr = engine(backend);
        let lines = ocr.detect(&DynamicImage::new_rgb8(2048, 2048)).unwrap();
        assert_eq!(lines.len(), 1);
        let xs: Vec<f32> = lines[0].quad.iter().map(|p| p[0]).collect();
        assert!(xs.iter().cloned().fold(f32::MAX, f32::min) > 190.0);
        assert!(xs.iter().cloned().fold(f32::MIN, f32::max) < 250.0);
    }

    #[test]
    fn low_score_noise_and_empty_pages_yield_no_lines() {
        let mut low = PaintedBackend::blank();
        low.paint(rect(100, 100, 140, 400), 0.5);
        assert!(engine(low)
            .detect(&DynamicImage::new_rgb8(1024, 1024))
            .unwrap()
            .is_empty());

        let mut tiny = PaintedBackend::blank();
        tiny.paint(rect(100, 100, 101, 101), 5.0);
        assert!(engine(tiny)
            .detect(&DynamicImage::new_rgb8(1024, 1024))
            .unwrap()
            .is_empty());

        let empty = PaintedBackend::blank();
        assert!(engine(empty)
            .detect(&DynamicImage::new_rgb8(1024, 1024))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn degenerate_image_sizes_do_not_panic() {
        for (w, h) in [(1, 1), (4000, 50), (50, 4000), (0, 10)] {
            let mut ocr = engine(PaintedBackend::blank());
            assert!(ocr
                .detect(&DynamicImage::new_rgb8(w, h))
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn wrong_logit_length_is_reported_as_an_inference_error() {
        let backend = PaintedBackend {
            logits: vec![0.0; 10],
        };
        let err = engine(backend)
            .detect(&DynamicImage::new_rgb8(8, 8))
            .unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)));
    }
}
