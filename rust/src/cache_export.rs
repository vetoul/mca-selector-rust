//! Region PNG directory layout used by the Java cache command.
use crate::{
    selection::Selection,
    tiles::{Display, WIDTH, fingerprint, matches_stamp, render_levels},
    world::World,
};
use anyhow::{Context, Result, ensure};
use md5::{Digest, Md5};
use rayon::prelude::*;
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};

const ZOOMS: [usize; 6] = [1, 2, 4, 8, 16, 32];

/// Java's UUID.nameUUIDFromBytes, using the absolute region directory in UTF-8.
/// The version and variant bits form part of the on-disk directory name.
fn cache_name(dir: &Path) -> Result<String> {
    let path = dir
        .to_str()
        .context("Cache directory name requires a Unicode region path")?;
    #[cfg(windows)]
    let normalized = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    };
    #[cfg(windows)]
    let path = normalized.as_str();
    let mut bytes = Md5::digest(path.as_bytes());
    bytes[6] = (bytes[6] & 15) | 0x30;
    bytes[8] = (bytes[8] & 63) | 0x80;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_tile(path: &Path, side: usize, pixels: &[u8]) -> Result<()> {
    let mut file = BufWriter::new(fs::File::create_new(path)?);
    let mut encoder = png::Encoder::new(&mut file, side as u32, side as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut out = encoder.write_header()?;
    out.write_image_data(pixels)?;
    out.finish()?;
    file.flush()?;
    Ok(())
}

pub fn export_cache(
    world: &World,
    selected: &Selection,
    output: &Path,
    display: Display,
    zoom: Option<usize>,
) -> Result<usize> {
    let levels = match zoom.as_ref() {
        Some(z) => {
            ensure!(ZOOMS.contains(z), "Zoom level must be 1, 2, 4, 8, 16 or 32");
            std::slice::from_ref(z)
        }
        None => &ZOOMS[..],
    };
    ensure!(!output.try_exists()?, "Choose a new cache directory");
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(world.base.canonicalize()?),
        "Cache output inside the world"
    );
    let stage = tempfile::Builder::new()
        .prefix(".mca-tiles-")
        .tempdir_in(parent)?;
    let source = world.root.join("region");
    let cache = stage.path().join(cache_name(&source)?);
    let dirs = levels
        .iter()
        .map(|scale| cache.join(scale.to_string()))
        .collect::<Vec<_>>();
    for dir in &dirs {
        fs::create_dir_all(dir)?;
    }
    let regions = world
        .regions
        .keys()
        .copied()
        .filter(|&r| !selected.mask(r).is_empty())
        .collect::<Vec<_>>();
    ensure!(!regions.is_empty(), "No regions selected");
    let batch = regions.len().div_ceil(rayon::current_num_threads().min(4));
    regions
        .par_chunks(batch)
        .try_for_each(|group| -> Result<()> {
            for &r in group {
                let path = source.join(r.name());
                let mut stamp = fingerprint(&path)?;
                let images = render_levels(&world.root, r, display, &mut stamp, levels)
                    .with_context(|| format!("Rendering {}", r.name()))?;
                ensure!(
                    matches_stamp(&stamp, &fingerprint(&path)?, &path, r)?,
                    "Region changed while rendering"
                );
                let name = format!("r.{}.{}.png", r.0, r.1);
                for ((dir, scale), pixels) in dirs.iter().zip(levels).zip(images) {
                    write_tile(&dir.join(&name), WIDTH / scale, &pixels)?;
                }
            }
            Ok(())
        })?;
    ensure!(!output.try_exists()?, "Destination appeared during export");
    fs::rename(stage.path(), output)?;
    Ok(regions.len() * levels.len())
}
