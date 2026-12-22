//! Read only our last GPUI frame. Other windows and the desktop never
//! enter this path, even when another application covers the map.
use super::*;
use ::image::RgbaImage;
use anyhow::{Context as _, Result, ensure};
use std::{io::Write, path::Path};

struct Crop {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}
impl Crop {
    fn new(bounds: Bounds<Pixels>, scale: f32, frame: (u32, u32)) -> Result<Self> {
        // Round inwards at fractional display scales so the controls and
        // sidebar can never contribute an outside row of pixels.
        let left = (f32::from(bounds.origin.x) * scale).ceil() as u32;
        let top = (f32::from(bounds.origin.y) * scale).ceil() as u32;
        let right = (f32::from(bounds.origin.x + bounds.size.width) * scale).floor() as u32;
        let bottom = (f32::from(bounds.origin.y + bounds.size.height) * scale).floor() as u32;
        ensure!(
            left < right && top < bottom && right <= frame.0 && bottom <= frame.1,
            "Map size changed. Wait for the next frame and try again."
        );
        Ok(Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
    // Borrow only the visible span of each GPU row.
    fn rows<'a>(&self, image: &'a RgbaImage) -> impl Iterator<Item = &'a [u8]> {
        let stride = image.width() as usize * 4;
        let left = self.x as usize * 4;
        let right = left + self.width as usize * 4;
        image
            .as_raw()
            .chunks_exact(stride)
            .skip(self.y as usize)
            .take(self.height as usize)
            .map(move |row| &row[left..right])
    }

    fn save(&self, image: RgbaImage, path: &Path) -> Result<()> {
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("Choose a file name")?)?;
        let mut encoder = png::Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer_with_size(128 * 1024)?;
        for row in self.rows(&image) {
            stream.write_all(row)?;
        }
        stream.finish()?;
        writer.finish()?;
        file.persist_noclobber(path)
            .context(tr("Choose a new file for the screenshot"))?;
        Ok(())
    }
}

impl Studio {
    /// Ignore hover styling outside the map when comparing hidden GPU frames.
    #[cfg(test)]
    pub(super) fn map_checksum(&self, win: &Window, image: &RgbaImage) -> Result<u32> {
        let crop = Crop::new(self.bounds.get(), win.scale_factor(), image.dimensions())?;
        Ok(crop.rows(image).fold(0, twox_hash::XxHash32::oneshot))
    }

    pub(super) fn screenshot(&mut self, win: &Window) {
        if self.busy || self.world.is_none() {
            return;
        }
        let bounds = self.bounds.get();
        let scale = win.scale_factor();
        let frame = win.render_to_image();
        self.prepare_output();
        self.start("Saving map screenshot…", move || {
            let image = frame.context(tr("Could not render the map screenshot"))?;
            let crop = Crop::new(bounds, scale, image.dimensions())?;
            let Some(path) = rfd::FileDialog::new()
                .set_title(tr("Save screenshot"))
                .add_filter("PNG", &["png"])
                .set_file_name("map-view.png")
                .save_file()
            else {
                return Ok(Update::Cancelled);
            };
            crop.save(image, &path)?;
            Ok(Update::Done(format!(
                "{}   ·   {} × {}   ·   {}",
                tr("Screenshot saved"),
                crop.width,
                crop.height,
                path.display()
            )))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_dpi_excludes_toolbar_and_rejects_stale_bounds() -> Result<()> {
        let bounds = Bounds::new(point(px(2.), px(3.)), size(px(8.), px(6.)));
        let crop = Crop::new(bounds, 1.25, (15, 14))?;
        assert_eq!((crop.x, crop.y, crop.width, crop.height), (3, 4, 9, 7));
        assert!(Crop::new(bounds, 1.25, (11, 14)).is_err());
        assert!(Crop::new(bounds, 0., (15, 14)).is_err());
        let frame = RgbaImage::from_fn(15, 14, |x, y| ::image::Rgba([x as u8, y as u8, 199, 255]));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("view.png");
        crop.save(frame.clone(), &path)?;
        let saved = ::image::open(&path)?.into_rgba8();
        assert_eq!(saved.dimensions(), (9, 7));
        for (x, y, p) in saved.enumerate_pixels() {
            assert_eq!(p, frame.get_pixel(x + 3, y + 4));
        }
        assert!(crop.save(RgbaImage::new(15, 14), &path).is_err());
        assert_eq!(saved, ::image::open(path)?.into_rgba8());
        Ok(())
    }
}
