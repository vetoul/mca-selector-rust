//! A checkerboard repeats in window space so panning terrain needs no new texture.
//! GPUI clips the last repetition, leaving the squares at full size.
use super::{RenderImage, Window, rect};
use gpui::{Bounds, Pixels};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    #[default]
    Slate,
    Black,
    Grey,
    White,
    Checks,
    Purple,
    Blue,
}

const EDGE: u32 = 256;
const SQUARE: u32 = 16;

impl Backdrop {
    pub const ALL: [Self; 7] = [
        Self::Slate,
        Self::Black,
        Self::Grey,
        Self::White,
        Self::Checks,
        Self::Purple,
        Self::Blue,
    ];

    pub fn colors(self) -> [u32; 2] {
        match self {
            Self::Slate => [0x0d141c; 2],
            Self::Black => [0; 2],
            Self::Grey => [0x808080; 2],
            Self::White => [0xffffff; 2],
            Self::Checks => [0x343741, 0x555866],
            Self::Purple => [0x31263f, 0x503963],
            Self::Blue => [0x15263b, 0x234363],
        }
    }

    fn checker(self) -> RenderImage {
        let colors = self.colors().map(|rgb| {
            let [b, g, r, _] = rgb.to_le_bytes();
            image::Rgba([b, g, r, 255])
        });
        let pixels = image::RgbaImage::from_fn(EDGE, EDGE, |x, y| {
            colors[((x / SQUARE + y / SQUARE) & 1) as usize]
        });
        RenderImage::new([image::Frame::new(pixels)])
    }

    pub(super) fn paint(self, bounds: Bounds<Pixels>, win: &mut Window) {
        static GREY: OnceLock<Arc<RenderImage>> = OnceLock::new();
        static PURPLE: OnceLock<Arc<RenderImage>> = OnceLock::new();
        static BLUE: OnceLock<Arc<RenderImage>> = OnceLock::new();
        let slot = match self {
            Self::Checks => &GREY,
            Self::Purple => &PURPLE,
            Self::Blue => &BLUE,
            _ => return, // The solid color comes from the viewport itself.
        };
        let image = slot.get_or_init(|| Arc::new(self.checker()));
        let edge = EDGE as f32;
        let origin = bounds.origin;
        for row in 0..(f32::from(bounds.size.height) / edge).ceil() as u32 {
            for col in 0..(f32::from(bounds.size.width) / edge).ceil() as u32 {
                let tile = rect(
                    f32::from(origin.x) + col as f32 * edge,
                    f32::from(origin.y) + row as f32 * edge,
                    edge,
                    edge,
                );
                let _ = win.paint_image(bounds, tile, Default::default(), image.clone(), 0, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checker_repeats_across_texture_boundary_in_bgra() {
        for style in [Backdrop::Checks, Backdrop::Purple, Backdrop::Blue] {
            let image = style.checker();
            let bytes = image.as_bytes(0).unwrap();
            let pixel = |x: u32, y: u32| {
                let i = ((y * EDGE + x) * 4) as usize;
                u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
            };
            let [a, b] = style.colors().map(|v| v | 0xff000000);
            assert_ne!(a, b);
            assert_eq!(pixel(0, 0), a);
            assert_eq!(pixel(SQUARE - 1, SQUARE - 1), a);
            assert_eq!(pixel(EDGE - 1, 0), b);
            assert_eq!(pixel(0, EDGE - 1), b);
            assert_eq!(pixel(EDGE - 1, EDGE - 1), a);
        }
    }
}
