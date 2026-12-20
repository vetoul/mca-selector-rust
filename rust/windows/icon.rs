//! Generate the four-square application mark at Windows shell and taskbar sizes.
use std::io::Write;

fn rounded(x: f32, y: f32, side: f32, radius: f32) -> bool {
    let a = (x.abs() - (side * 0.5 - radius)).max(0.);
    let b = (y.abs() - (side * 0.5 - radius)).max(0.);
    a * a + b * b <= radius * radius
}

fn frame(n: usize) -> Vec<u8> {
    const COLORS: [[u8; 3]; 4] = [
        [45, 152, 125],
        [99, 226, 195],
        [67, 138, 133],
        [162, 247, 208],
    ];
    let mut bytes = Vec::with_capacity(n * n * 4);
    for row in 0..n {
        for col in 0..n {
            let sample = |v: usize| (v as f32 + 0.5) / n as f32 * 32. - 16.;
            let x = sample(col);
            let y = sample(row);
            let i = usize::from(x > 0.) + 2 * usize::from(y > 0.);
            let coverage = |test: &dyn Fn(f32, f32) -> bool| -> u16 {
                let mut hits = 0;
                for a in 0..4 {
                    for b in 0..4 {
                        let offset = |k: i32| (k as f32 - 1.5) * 8. / n as f32;
                        hits += u16::from(test(x + offset(a), y + offset(b)));
                    }
                }
                hits
            };
            let base = coverage(&|x, y| rounded(x, y, 32., 7.));
            let mark = coverage(&|x, y| rounded(x.abs() - 7., y.abs() - 7., 12., 2.));
            for (fg, bg) in COLORS[i].into_iter().zip([16u16, 23, 31]) {
                bytes.push(((u16::from(fg) * mark + bg * (16 - mark) + 8) / 16) as u8);
            }
            bytes.push(((255 * base + 8) / 16) as u8);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, n as u32, n as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&bytes)
            .unwrap();
    }
    out
}

// Windows uses a zero size byte for the 256 px image. The directory
// contains offsets to independent PNG streams for each scale.
pub fn write(mut out: impl Write) -> std::io::Result<()> {
    let sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let images = sizes.map(frame);
    out.write_all(&[0, 0, 1, 0, sizes.len() as u8, 0])?;
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (size, png) in sizes.iter().zip(&images) {
        let n = *size as u8;
        out.write_all(&[n, n, 0, 0, 1, 0, 32, 0])?;
        let len = png.len() as u32;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(&offset.to_le_bytes())?;
        offset += len;
    }
    for image in images {
        out.write_all(&image)?;
    }
    Ok(())
}
