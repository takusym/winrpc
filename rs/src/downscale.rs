//! Shrinks a captured frame for `?maxw=`. The same Catmull-Rom filter as
//! `image::imageops::resize`, with SIMD: about 30 times as fast on a
//! 2560x1600 frame, and the resize was slower than everything after it.

use fast_image_resize::{
    images::{Image, ImageRef},
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
};
use image::RgbImage;

pub fn downscale(frame: &RgbImage, width: u32, height: u32) -> Result<RgbImage, String> {
    let source = ImageRef::new(
        frame.width(),
        frame.height(),
        frame.as_raw(),
        PixelType::U8x3,
    )
    .map_err(|error| error.to_string())?;
    let mut scaled = Image::new(width, height, PixelType::U8x3);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    Resizer::new()
        .resize(&source, &mut scaled, &options)
        .map_err(|error| error.to_string())?;
    RgbImage::from_raw(width, height, scaled.into_vec()).ok_or_else(|| "bad-frame".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{imageops, Rgb};

    /// Flat panels, one-pixel lines and text-like specks: the hard edges of a desktop.
    fn desktop(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            if x % 97 == 0 || y % 61 == 0 {
                Rgb([20, 20, 20])
            } else if (x / 97 + y / 61) % 3 == 0 && (x * 7 + y * 13) % 5 < 2 {
                Rgb([0, 90, 200])
            } else {
                Rgb([245, 240, (x * 255 / width) as u8])
            }
        })
    }

    #[test]
    fn downscale_gives_the_size_asked_for_and_nearly_the_pixels_of_the_image_crate() {
        let frame = desktop(1003, 701);
        for (width, height) in [(640, 447), (333, 233), (1, 1)] {
            let ours = downscale(&frame, width, height).unwrap();
            assert_eq!(ours.dimensions(), (width, height));
            let theirs = imageops::resize(&frame, width, height, imageops::FilterType::CatmullRom);
            let worst = ours
                .as_raw()
                .iter()
                .zip(theirs.as_raw())
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(worst <= Some(12), "{width}x{height}: {worst:?}");
        }
    }
}
