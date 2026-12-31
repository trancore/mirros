use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use jpeg_encoder::{ColorType, Encoder};
use mirrors_lan::Error;

#[derive(Default)]
pub(crate) struct JpegEncoder {
    resize: Resizer,
    output: Option<Image<'static>>,
}

impl JpegEncoder {
    pub(crate) fn encode(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        maximum_edge: u32,
        quality: u8,
    ) -> Result<Vec<u8>, Error> {
        let edge = width.max(height);
        let (pixels, width, height) = if edge <= maximum_edge {
            (rgba, width, height)
        } else {
            let scaled_width = (width * maximum_edge / edge).max(1);
            let scaled_height = (height * maximum_edge / edge).max(1);
            let source = ImageRef::new(width, height, rgba, PixelType::U8x4)?;
            let destination = self
                .output
                .get_or_insert_with(|| Image::new(scaled_width, scaled_height, PixelType::U8x4));
            if destination.width() != scaled_width || destination.height() != scaled_height {
                *destination = Image::new(scaled_width, scaled_height, PixelType::U8x4);
            }
            let options = ResizeOptions::new()
                .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
                .use_alpha(false);
            self.resize.resize(&source, destination, &options)?;
            (destination.buffer(), scaled_width, scaled_height)
        };
        let mut jpeg = Vec::new();
        Encoder::new(&mut jpeg, quality).encode(
            pixels,
            width.try_into()?,
            height.try_into()?,
            ColorType::Rgba,
        )?;
        Ok(jpeg)
    }
}
