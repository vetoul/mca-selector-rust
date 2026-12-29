//! Interactive terrain overlays must match a strict render of the same files.
use anyhow::Result;
use mca_selector::{
    fixture,
    overlay::{Metric, Overlay},
    region::Writer,
    selection::Region,
    tiles::{Display, PreviewSession, Rendered, Tiles},
};
use std::{fs, time::Instant};

fn checked(
    tiles: &Tiles,
    session: &PreviewSession,
    region: Region,
    overlay: &Overlay,
    stride: usize,
) -> Result<Rendered> {
    let (tile, damage) = tiles.preview_tracked(region, Some(overlay.clone()), stride, session)?;
    assert!(damage.is_none());
    let strict = tiles.render_at(region, Some(overlay.clone()), stride)?;
    assert_eq!(tile.values, strict.values);
    assert!(
        tile.pixels == strict.pixels,
        "{region:?} at stride {stride}"
    );
    Ok(tile)
}

#[test]
fn smooth_edges_recheck_external_chunks_before_reusing_the_neighbour() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir(&dir)?;
    let west = Region(0, 0);
    let east = Region(1, 0);
    let mut writer = Writer::create(&dir.join(west.name()))?;
    writer.push(31, 1, &fixture::chunk(31, 0, false)?)?;
    writer.finish()?;
    let mut writer = Writer::create(&dir.join(east.name()))?;
    writer.push(0, 1, &[0, 0, 0, 1, 130])?;
    writer.finish()?;
    let path = dir.join("c.32.0.mcc");
    let tiles = Tiles::open(tmp.path(), &tmp.path().join("tiles"), Display::default())?;
    let session = PreviewSession::default();
    let overlay = Overlay::parse(Metric::Path, "0", "12000", None)?
        .with_data("region/InhabitedTime")?
        .continuous();
    fs::write(&path, &fixture::chunk(32, 0, false)?[5..])?;
    checked(&tiles, &session, east, &overlay, 16)?;
    let original = checked(&tiles, &session, west, &overlay, 1)?;
    // Only the external payload changed. No request for the east tile yet.
    fs::write(&path, &fixture::chunk(0, 0, true)?[5..])?;
    let changed = checked(&tiles, &session, west, &overlay, 1)?;
    assert_ne!(
        original.pixels[511 * 4..512 * 4],
        changed.pixels[511 * 4..512 * 4]
    );
    let tile = checked(&tiles, &session, east, &overlay, 2)?;
    assert_eq!(tile.values.unwrap()[0], 0);

    fs::remove_file(&path)?;
    let (_, damage) = tiles.preview_tracked(east, Some(overlay.clone()), 1, &session)?;
    assert!(damage.unwrap().slots.contains(0));
    // A missing neighbour must not hide the healthy tile or leak into export.
    let (tile, damage) = tiles.preview_tracked(west, Some(overlay.clone()), 1, &session)?;
    assert!(damage.is_none());
    let local = tiles.render_at(west, Some(overlay.clone().with_smoothing(true)), 1)?;
    assert!(tile.pixels == local.pixels);
    assert!(tiles.render_at(west, Some(overlay.clone()), 1).is_err());
    fs::write(&path, &fixture::chunk(32, 0, false)?[5..])?;
    assert!(checked(&tiles, &session, west, &overlay, 1)?.pixels == original.pixels);
    Ok(())
}

#[test]
#[ignore = "requires a copy of the MCWorldLib sample at MCA_SELECTOR_ENTITY_FIXTURE"]
fn time_terrain_overlay_redraws() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var_os("MCA_SELECTOR_ENTITY_FIXTURE").unwrap());
    let tmp = tempfile::tempdir()?;
    let tiles = Tiles::open(&root, &tmp.path().join("tiles"), Display::default())?;
    let regions: Vec<_> = (-2..=0)
        .flat_map(|x| [-1, 0].map(|z| Region(x, z)))
        .collect();
    for (metric, query, total) in [
        (Metric::Path, "region/Level/InhabitedTime", 883_502),
        (Metric::Blocks, "stone", 17_622_689),
    ] {
        let shared = PreviewSession::default();
        let initial = Overlay::preset(metric).with_data(query)?;
        let mut sum = 0;
        for &r in &regions {
            let tile = checked(&tiles, &shared, r, &initial, 16)?;
            sum += tile.values.unwrap().iter().sum::<i64>();
        }
        assert_eq!(sum, total);
        for (stride, smooth) in [(4, false), (1, true)] {
            let mut style =
                Overlay::parse(metric, "0", "32000", Some((0.9, 0.2)))?.with_data(query)?;
            if smooth {
                style = style.continuous();
            }
            let reference = regions
                .iter()
                .map(|&r| tiles.render_at(r, Some(style.clone()), stride))
                .collect::<Result<Vec<_>>>()?;
            let mut times = [Vec::new(), Vec::new()];
            for pass in 0..8 {
                for reuse in [pass % 2 == 0, pass % 2 != 0] {
                    let fresh = PreviewSession::default();
                    let session = if reuse { &shared } else { &fresh };
                    let start = Instant::now();
                    let frames = regions
                        .iter()
                        .map(|&r| tiles.preview_tracked(r, Some(style.clone()), stride, session))
                        .collect::<Result<Vec<_>>>()?;
                    let elapsed = start.elapsed();
                    for ((tile, damage), expected) in frames.iter().zip(&reference) {
                        assert!(damage.is_none() && tile.pixels == expected.pixels);
                        assert_eq!(tile.values, expected.values);
                    }
                    if pass >= 2 {
                        times[usize::from(reuse)].push(elapsed.as_secs_f64() * 1000.);
                    }
                }
            }
            for (mode, mut samples) in ["fresh", "reused"].into_iter().zip(times) {
                samples.sort_by(f64::total_cmp);
                let median = (samples[2] + samples[3]) / 2.;
                println!(
                    "{metric:?} stride={stride} smooth={smooth} total={sum} {mode} median={median:.3} ms {samples:.3?}"
                );
            }
        }
    }
    Ok(())
}
