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
