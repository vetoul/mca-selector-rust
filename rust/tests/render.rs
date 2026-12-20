use anyhow::Result;
use conic_worldmap::{RenderOptions, RenderRequest, WorldMap};
use mca_selector::{
    fixture,
    region::{Writer, encode},
    selection::{Region, Selection},
    tiles::{Display, Tiles, VerticalView, export_image},
    world::World,
};
use std::fs;

#[test]
fn streamed_surface_matches_original_renderer_and_sparse_exports() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("map");
    fixture::generate(&root, 1, true)?;
    let db = tmp.path().join("cache");
    let tiles = Tiles::open(&root, &db, Display::default())?;
    let r = Region(0, 0);
    let image = tiles.tile(r)?;
    let reference = WorldMap::open(&root)?.render(
        &RenderRequest::new(256, 256, 512, 512),
        &RenderOptions::default(),
    )?;
    assert_eq!(image.len(), reference.pixels.len());
    assert!(image == reference.pixels);
    assert!(tiles.tile(r)? == image);
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    selection.set(2, 1, true);
    let output = tmp.path().join("test.png");
    export_image(
        &World::open(&root)?,
        &selection,
        &output,
        &db,
        Display::default(),
    )?;
    let png = image::open(&output)?.into_rgba8();
    assert_eq!(png.dimensions(), (48, 32));
    assert_eq!(png.get_pixel(0, 0)[3], 255);
    assert_eq!(png.get_pixel(24, 0)[3], 0);
    assert_eq!(png.get_pixel(47, 31)[3], 255);
    assert!(
        export_image(
            &World::open(&root)?,
            &selection,
            &output,
            &db,
            Display::default()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn overlay_reads_metadata_and_custom_ranges() -> Result<()> {
    use mca_selector::overlay::{Metric, Overlay};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("root");
    fixture::generate(&root, 1, false)?;
    for (metric, expected) in [
        (Metric::InhabitedTime, 193),
        (Metric::LastUpdate, 1234760),
        (Metric::Timestamp, 1700000001),
        (Metric::DataVersion, 3465),
        (Metric::Entities, 0),
        (Metric::BlockEntities, 0),
    ] {
        assert_eq!(metric.read(&root, Region(0, 0))?[1], expected);
        assert_eq!(Metric::parse(metric.name())?, metric);
    }
    let overlay = Overlay::parse(
        Metric::InhabitedTime,
        "1 minute",
        "2 minutes",
        Some((2. / 3., 0.)),
    )?;
    assert_eq!(overlay.color(-1).to_le_bytes(), [0, 0, 255, 255]);
    assert_eq!(overlay.color(1800).to_le_bytes(), [0, 255, 0, 255]);
    assert_eq!(overlay.color(3000).to_le_bytes(), [255, 0, 0, 255]);
    assert!(Overlay::parse(Metric::Entities, "2", "2", None).is_err());
    assert!(Overlay::parse(Metric::Timestamp, "1", "2", Some((1., 2.))).is_err());
    Ok(())
}

#[test]
fn external_payload_change_invalidates_tile_without_touching_region() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("region");
    fs::create_dir(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 88, &[0, 0, 0, 1, 130])?;
    writer.finish()?;
    let path = dir.join("c.0.0.mcc");
    let tiles = Tiles::open(root, &root.join("cache"), Display::default())?;
    let r = Region(0, 0);
    fs::write(&path, &fixture::chunk(0, 0, false)?[5..])?;
    let flat = tiles.tile(r)?;
    assert!(tiles.tile(r)? == flat);
    fs::write(&path, &fixture::chunk(0, 0, true)?[5..])?;
    assert!(tiles.tile(r)? != flat);
    fs::remove_file(&path)?;
    assert!(tiles.tile(r).is_err());
    Ok(())
}

#[test]
fn stream_sparse_negative_map_across_strip_and_region_boundaries() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("region");
    fs::create_dir(&dir)?;
    let mut s = Selection::default();
    let points = [(-1, -1), (0, 0), (2, 17), (511, 32)];
    for (x, z) in points {
        s.set(x, z, true);
    }
    for (&r, m) in &s.regions {
        let mut writer = Writer::create(&dir.join(r.name()))?;
        for i in m.indices() {
            let (x, z) = r.chunk(i);
            writer.push(i, 8, &fixture::chunk(x, z, true)?)?;
        }
        writer.finish()?;
    }
    let out = root.join("sparse.png");
    export_image(
        &World::open(root)?,
        &s,
        &out,
        &root.join("cache"),
        Display::default(),
    )?;
    let im = image::open(&out)?.into_rgba8();
    assert_eq!(im.dimensions(), (8208, 544));
    for (x, z) in points {
        for d in [0, 15] {
            assert_eq!(
                im.get_pixel(((x + 1) * 16 + d) as u32, ((z + 1) * 16 + d) as u32)[3],
                255
            );
        }
    }
    assert_eq!(im.get_pixel(3100, 300)[3], 0);
    Ok(())
}

#[test]
fn standalone_region_layers_caves_and_changed_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("region"))?;
    let path = root.join("region/r.0.0.mca");
    let section = |y: i8, name: &str| fastnbt::nbt!({"Y":y,"block_states":{"palette":[{"Name":name}]},"biomes":{"palette":["minecraft:plains"]}});
    let sections = vec![
        section(0, "minecraft:sand"),
        section(1, "minecraft:air"),
        section(2, "minecraft:stone"),
    ];
    let chunk = fastnbt::nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"yPos":0,"sections":sections});
    let mut writer = Writer::create(&path)?;
    writer.push(0, 123, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
    writer.finish()?;
    let db = root.join("db");
    let sample = |view| -> Result<Vec<u8>> {
        let opts = Display {
            view,
            shading: false,
            ..Default::default()
        };
        Ok(Tiles::open(root, &db, opts)?.tile(Region(0, 0))?[..4].to_vec())
    };
    let sand = sample(VerticalView::Layer(8))?;
    let stone = sample(VerticalView::Surface)?;
    assert_ne!(stone, sand);
    assert_eq!(sand[3], 255);
    assert_eq!(stone[3], 255);
    assert_eq!(sample(VerticalView::Caves(64))?, sand);
    assert_eq!(sample(VerticalView::Below(24))?, sand);
    assert_eq!(sample(VerticalView::Layer(17))?, vec![0; 4]);
    fs::write(&path, vec![0u8; 8192])?;
    assert_eq!(sample(VerticalView::Surface)?, vec![0; 4]);
    Ok(())
}
