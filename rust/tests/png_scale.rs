use anyhow::Result;
use mca_selector::{
    fixture,
    overlay::{Metric, Overlay},
    selection::{Region, Selection},
    tiles::{Display, PngBounds, PngExport, PngScale, Tiles},
    world::World,
};
use std::{collections::BTreeMap, fs, process::Command};

#[test]
fn png_matches_viewer_across_four_regions_and_transparent_gaps() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("terrain");
    fixture::generate(&root, 2, true)?;
    let world = World::open(&root)?;
    let display = Display::default();
    let db = temp.path().join("tiles.sqlite");
    let tiles = Tiles::open_world(&world, &db, display)?;
    let mut chosen = Selection::default();
    for (x, z) in [
        (-2, -1),
        (-1, -1),
        (0, -1),
        (1, 0),
        (-1, 0),
        (0, 0),
        (-2, 1),
        (2, 1),
    ] {
        chosen.set(x, z, true);
    }
    let bounds = PngBounds::measure(&world, &chosen)?;
    for scale in PngScale::ALL {
        let stride = scale.blocks();
        let chunk = 16 / stride;
        let side = 32 * chunk;
        for (i, overlay) in [
            None,
            Some(Overlay::preset(Metric::InhabitedTime).with_smoothing(false)),
            Some(
                Overlay::preset(Metric::InhabitedTime)
                    .with_smoothing(true)
                    .continuous(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let dest = temp.path().join(format!("{stride}-{i}.png"));
            PngExport {
                scale,
                display,
                overlay: overlay.as_ref(),
            }
            .save(&world, &chosen, &dest, &db, &Default::default())?;
            let image = image::open(&dest)?.into_rgba8();
            assert_eq!(bounds.dimensions(scale), (5 * chunk, 3 * chunk));
            assert_eq!(image.dimensions(), ((5 * chunk) as u32, (3 * chunk) as u32));
            let mut expected = BTreeMap::new();
            for &region in chosen.regions.keys() {
                expected.insert(
                    region,
                    tiles.render_at(region, overlay.clone(), stride)?.pixels,
                );
            }
            for (x, z, value) in image.enumerate_pixels() {
                let (cx, cz) = (
                    (x as usize / chunk) as i32 - 2,
                    (z as usize / chunk) as i32 - 1,
                );
                let (region, slot) = Region::at(cx, cz);
                if !chosen.contains(cx, cz) {
                    assert_eq!(value.0, [0; 4]);
                    continue;
                }
                let col = (slot % 32) * chunk + x as usize % chunk;
                let row = (slot / 32) * chunk + z as usize % chunk;
                let start = (row * side + col) * 4;
                assert_eq!(
                    value.0,
                    expected[&region][start..start + 4],
                    "stride {stride}, overlay {i}, pixel {x},{z}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn repeating_overview_uses_a_fraction_of_the_raw_pixel_bytes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("uniform");
    fixture::generate(&root, 2, false)?;
    let dest = temp.path().join("overview.png");
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    PngExport {
        display: Display::default(),
        scale: "16".parse().unwrap(),
        overlay: None,
    }
    .save(
        &World::open(&root)?,
        &all,
        &dest,
        &temp.path().join("tiles"),
        &Default::default(),
    )?;
    let map = image::open(&dest)?.into_rgba8();
    assert_eq!(map.dimensions(), (64, 64));
    let sand = map.get_pixel(0, 0);
    let grass = map.get_pixel(1, 0);
    assert_ne!(sand, grass);
    for (x, z, pixel) in map.enumerate_pixels() {
        assert_eq!(pixel, if (x + z) % 4 == 0 { sand } else { grass });
    }
    // Leave ample room for differences between supported compressor builds.
    assert!(fs::metadata(dest)?.len() < map.as_raw().len() as u64 / 4);
    Ok(())
}

#[test]
fn downsampled_strip_keeps_pixels_in_the_last_chunk_row() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("world");
    fixture::generate(&root, 1, true)?;
    let world = World::open(&root)?;
    let dest = temp.path().join("strips.png");
    let db = temp.path().join("cache");
    let mut chosen = Selection::default();
    chosen.set(-2304, 0, true);
    chosen.set(0, 31, true);
    let display = Display::default();
    PngExport {
        display,
        scale: "2".parse().unwrap(),
        overlay: None,
    }
    .save(&world, &chosen, &dest, &db, &Default::default())?;
    let actual = image::open(dest)?.into_rgba8();
    assert_eq!(actual.dimensions(), (18_440, 256));
    let tile = Tiles::open_world(&world, &db, display)?.render_at(Region(0, 0), None, 2)?;
    for row in 248..256 {
        for x in 0..8 {
            let offset = (row * 256 + x) * 4;
            assert_eq!(
                actual.get_pixel(18432 + x as u32, row as u32).0,
                tile.pixels[offset..offset + 4]
            );
        }
    }
    assert!(actual.pixels().filter(|p| p[3] != 0).count() <= 64);
    Ok(())
}

#[test]
fn cli_downscales_a_canvas_that_exceeds_the_full_size_limit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("world");
    fixture::generate(&root, 1, false)?;
    let csv = temp.path().join("sparse.csv");
    let png = temp.path().join("map.png");
    fs::write(&csv, "0;0;0;0\n1000;0;32000;0\n")?;
    let run = |mode: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mca-selector"))
            .env("LOCALAPPDATA", temp.path())
            .args(["-m", mode, "-w"])
            .arg(&root)
            .arg("-s")
            .arg(&csv)
            .arg("-o")
            .arg(&png)
            .args(extra)
            .output()
    };
    for (mode, opts) in [
        ("image", &[] as &[&str]),
        ("image", &["--blocks-per-pixel", "3"]),
        ("select", &["--blocks-per-pixel", "16"]),
    ] {
        let out = run(mode, opts)?;
        assert!(!out.status.success() && !png.exists());
    }
    let out = run("image", &["--blocks-per-pixel", "16"])?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let map = image::open(&png)?.into_rgba8();
    assert_eq!(map.dimensions(), (32001, 1));
    assert_eq!(map.get_pixel(0, 0)[3], 255);
    assert_eq!(map.get_pixel(32000, 0)[3], 0);
    Ok(())
}
