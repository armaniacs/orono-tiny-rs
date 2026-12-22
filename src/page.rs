//! Prepared RGB8 page representation shared by detection and recognition.

use image::DynamicImage;

use crate::error::OronoError;

/// Maximum accepted length of either image side in pixels.
///
/// Fixed (not part of `OronoConfig`) so that untrusted input cannot raise it.
/// A 1200 dpi A3 scan (14032x19866) fits with margin.
pub(crate) const MAX_INPUT_SIDE: u32 = 65_535;

/// Maximum accepted `width * height` (2^27, about 134 Mpixel).
///
/// The page is converted to RGB8 (3 B/pixel, about 403 MB at the limit) and the
/// resampler adds buffers proportional to the source height. The recognizer
/// peak-memory measurements (docs/eval, section 10) show the process already
/// reaches roughly 0.6 GiB on dense pages, so the detector input is capped at a
/// size where the RGB8 copy stays well below that order. A 600 dpi A3 scan
/// (about 70 Mpixel) is accepted.
pub(crate) const MAX_INPUT_PIXELS: u64 = 1 << 27;

/// Rejects oversized images from their dimensions alone, before any allocation.
pub(crate) fn check_input_size(width: u32, height: u32) -> Result<(), OronoError> {
    let pixels = u64::from(width) * u64::from(height);
    if width > MAX_INPUT_SIDE || height > MAX_INPUT_SIDE || pixels > MAX_INPUT_PIXELS {
        return Err(OronoError::InputTooLarge {
            width,
            height,
            max_side: MAX_INPUT_SIDE,
            max_pixels: MAX_INPUT_PIXELS,
        });
    }
    Ok(())
}

/// Tightly packed RGB8 page image.
#[derive(Clone, Copy)]
pub(crate) struct RgbPage<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl<'a> RgbPage<'a> {
    pub(crate) fn new(data: &'a [u8], width: usize, height: usize) -> Self {
        Self {
            data,
            width,
            height,
        }
    }

    /// Verifies the input size limits and the tightly packed RGB8 length invariant.
    ///
    /// Test-only: production page construction validates through [`PageDims`]
    /// and [`PreparedPage::from_data`].
    #[cfg(test)]
    pub(crate) fn validate(&self) -> Result<(), OronoError> {
        let width = u32::try_from(self.width).unwrap_or(u32::MAX);
        let height = u32::try_from(self.height).unwrap_or(u32::MAX);
        check_input_size(width, height)?;
        let expected = self
            .width
            .checked_mul(self.height)
            .and_then(|pixels| pixels.checked_mul(3));
        if expected != Some(self.data.len()) {
            return Err(OronoError::Inference(format!(
                "unexpected rgb buffer length: expected {}x{}x3, got {}",
                self.width,
                self.height,
                self.data.len()
            )));
        }
        Ok(())
    }
}

/// Validated page dimensions within [`MAX_INPUT_SIDE`] / [`MAX_INPUT_PIXELS`].
///
/// This is the single size-validation boundary for page preparation: once
/// constructed, downstream preparation trusts the dimensions instead of
/// re-checking the same limits at every layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageDims {
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl PageDims {
    /// Checks the limits and returns the dimensions.
    pub(crate) fn checked(width: u32, height: u32) -> Result<Self, OronoError> {
        check_input_size(width, height)?;
        Ok(Self {
            width: width as usize,
            height: height as usize,
        })
    }
}

/// A validated RGB8 page prepared once for detection and recognition.
///
/// An RGB8 input is borrowed instead of copied; other image formats are
/// converted once. The fields are private and construction goes through
/// [`PreparedPage::from_dynamic`] or [`PreparedPage::from_rgb8`], so downstream
/// internal boundaries can rely on the size-limit and buffer-length invariants
/// without re-validating the page.
pub(crate) struct PreparedPage<'a> {
    data: std::borrow::Cow<'a, [u8]>,
    width: usize,
    height: usize,
}

impl std::fmt::Debug for PreparedPage<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("data_len", &self.data.len())
            .finish()
    }
}

impl<'a> PreparedPage<'a> {
    /// Prepares `image` using already validated dimensions.
    ///
    /// An RGB8 page is borrowed as-is; every other variant is converted to RGB8
    /// once. The size limits are not re-checked here because `dims` carries the
    /// proof that they were.
    pub(crate) fn from_dynamic(
        image: &'a DynamicImage,
        dims: PageDims,
    ) -> Result<Self, OronoError> {
        let data = match image {
            DynamicImage::ImageRgb8(rgb) => std::borrow::Cow::Borrowed(rgb.as_raw().as_slice()),
            _ => std::borrow::Cow::Owned(image.to_rgb8().into_raw()),
        };
        Self::from_data(data, dims)
    }

    /// Builds a validated page from an owned tightly packed RGB8 buffer.
    ///
    /// Test-only: production callers prepare pages from a [`DynamicImage`]
    /// through [`PreparedPage::from_dynamic`].
    #[cfg(test)]
    pub(crate) fn from_rgb8(
        data: Vec<u8>,
        width: usize,
        height: usize,
    ) -> Result<PreparedPage<'static>, OronoError> {
        let dims = PageDims::checked(
            u32::try_from(width).unwrap_or(u32::MAX),
            u32::try_from(height).unwrap_or(u32::MAX),
        )?;
        PreparedPage::from_data(std::borrow::Cow::Owned(data), dims)
    }

    fn from_data(
        data: std::borrow::Cow<'a, [u8]>,
        dims: PageDims,
    ) -> Result<PreparedPage<'a>, OronoError> {
        let expected = dims
            .width
            .checked_mul(dims.height)
            .and_then(|pixels| pixels.checked_mul(3));
        if expected != Some(data.len()) {
            return Err(OronoError::Inference(format!(
                "unexpected rgb buffer length: expected {}x{}x3, got {}",
                dims.width,
                dims.height,
                data.len()
            )));
        }
        Ok(Self {
            data,
            width: dims.width,
            height: dims.height,
        })
    }

    /// Borrows the validated page as the lightweight view used by the pipeline.
    pub(crate) fn as_rgb_page(&self) -> RgbPage<'_> {
        RgbPage::new(self.data.as_ref(), self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_check_boundaries() {
        assert!(check_input_size(MAX_INPUT_SIDE, 2048).is_ok());
        assert!(check_input_size(MAX_INPUT_SIDE + 1, 1).is_err());
        assert!(check_input_size(1, MAX_INPUT_SIDE + 1).is_err());
        assert!(check_input_size(1, 100_000_000).is_err());
        // 2^27 pixels exactly, within the side limit.
        assert!(check_input_size(16_384, 8_192).is_ok());
        assert!(check_input_size(16_384, 8_193).is_err());
        assert!(check_input_size(2480, 3508).is_ok());
        // u32::MAX squared overflows u32 and usize-32 arithmetic.
        assert!(matches!(
            check_input_size(u32::MAX, u32::MAX),
            Err(OronoError::InputTooLarge { .. })
        ));
    }

    #[test]
    fn rgb_page_validation_checks_length_and_size_limits() {
        assert!(RgbPage::new(&[0u8; 12], 2, 2).validate().is_ok());
        assert!(matches!(
            RgbPage::new(&[0u8; 11], 2, 2).validate(),
            Err(OronoError::Inference(_))
        ));
        assert!(RgbPage::new(&[], 0, 0).validate().is_ok());
        let empty: [u8; 0] = [];
        assert!(matches!(
            RgbPage::new(&empty, 1, MAX_INPUT_SIDE as usize + 1).validate(),
            Err(OronoError::InputTooLarge { .. })
        ));
    }

    #[test]
    fn prepared_page_from_rgb8_rejects_mismatched_length_and_oversized_dimensions() {
        let page = PreparedPage::from_rgb8(vec![0u8; 12], 2, 2).expect("valid page");
        assert_eq!(page.as_rgb_page().data, &[0u8; 12][..]);
        assert_eq!(
            (page.as_rgb_page().width, page.as_rgb_page().height),
            (2, 2)
        );

        let err = PreparedPage::from_rgb8(vec![0u8; 11], 2, 2).unwrap_err();
        assert!(matches!(err, OronoError::Inference(_)), "{err:?}");

        let err = PreparedPage::from_rgb8(Vec::new(), 1, MAX_INPUT_SIDE as usize + 1).unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn prepared_page_from_dynamic_accepts_zero_dimensions_and_typical_page() {
        let dims = |image: &DynamicImage| PageDims::checked(image.width(), image.height()).unwrap();
        let zero_image = DynamicImage::new_rgb8(0, 0);
        let zero = PreparedPage::from_dynamic(&zero_image, dims(&zero_image)).unwrap();
        let view = zero.as_rgb_page();
        assert_eq!((view.width, view.height, view.data.len()), (0, 0, 0));

        let image = DynamicImage::new_rgb8(8, 8);
        let page = PreparedPage::from_dynamic(&image, dims(&image)).unwrap();
        let view = page.as_rgb_page();
        assert_eq!(
            (view.width, view.height, view.data.len()),
            (8, 8, 8 * 8 * 3)
        );
    }

    #[test]
    fn prepared_page_from_dynamic_rejects_oversized_dimensions_before_conversion() {
        let tall = DynamicImage::ImageLuma8(image::GrayImage::new(1, MAX_INPUT_SIDE + 1));
        let err = PageDims::checked(tall.width(), tall.height()).unwrap_err();
        assert!(matches!(err, OronoError::InputTooLarge { .. }), "{err:?}");
    }

    #[test]
    fn prepared_page_borrows_rgb8_inputs_instead_of_copying() {
        let image = DynamicImage::new_rgb8(4, 4);
        let dims = PageDims::checked(image.width(), image.height()).unwrap();
        let page = PreparedPage::from_dynamic(&image, dims).unwrap();
        let view = page.as_rgb_page();
        assert_eq!(
            view.data.as_ptr(),
            image.as_rgb8().unwrap().as_raw().as_ptr(),
            "an RGB8 input must be borrowed, not copied"
        );
    }
}
