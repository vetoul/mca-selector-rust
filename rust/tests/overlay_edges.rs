use anyhow::Result;
use mca_selector::{
    fixture,
    overlay::{Metric, Overlay},
    region::{Writer, encode},
    selection::{Region, Selection},
    tiles::{Display, Tiles, export_with_overlay},
    world::World,
};
use std::{collections::BTreeMap, fs, path::Path};

// Center a 2x2 patch on either a four-region corner or the middle of a file.
fn patch(path: &Path, center: i32) -> Result<World> {
    let dir = path.join("region");
    fs::create_dir_all(&dir)?;
    let mut writers = BTreeMap::new();
    for (i, timestamp) in [0, 35, 65, 100].into_iter().enumerate() {
        let x = center - 1 + (i % 2) as i32;
        let z = center - 1 + (i / 2) as i32;
        let (r, slot) = Region::at(x, z);
        let writer = match writers.entry(r) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(Writer::create(&dir.join(r.name()))?)
            }
        };
        writer.push(slot, timestamp, &fixture::chunk(x, z, false)?)?;
    }
    for (_, w) in writers {
        w.finish()?;
    }
    World::open(path)
}

fn flat() -> Display {
    Display {
        shading: false,
        water: false,
        altitude: false,
        ..Display::default()
    }
}

#[test]
fn no_grid_lines_at_a_four_region_corner_or_in_a_cropped_png() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let split = patch(&tmp.path().join("split"), 0)?;
    let center = patch(&tmp.path().join("center"), 16)?;
    let db = tmp.path().join("cache.db");
    let overlay = Overlay::parse(Metric::Timestamp, "0", "100", None)?.with_smoothing(true);
    let continuous = overlay.clone().continuous();
    let a = Tiles::open_world(&split, &db, flat())?;
    let b = Tiles::open_world(&center, &db, flat())?;
    let mut changed = 0;
    for stride in [1, 2, 4, 8, 16] {
        let width = 512 / stride;
        let side = 16 / stride;
        let reference = b.render_at(Region(0, 0), Some(overlay.clone()), stride)?;
        for &r in split.regions.keys() {
            let (tile, errors) = a.preview_at(r, Some(continuous.clone()), stride)?;
            assert!(errors.is_none());
            let old = a.render_at(r, Some(overlay.clone()), stride)?;
            assert_eq!(tile.values, old.values);
            for y in 0..side {
                for x in 0..side {
                    let global_x = x + (r.0 + 1) as usize * side;
                    let global_z = y + (r.1 + 1) as usize * side;
                    let i = ((y + (-r.1) as usize * 31 * side) * width
                        + x
                        + (-r.0) as usize * 31 * side)
                        * 4;
                    let j = ((global_z + 15 * side) * width + global_x + 15 * side) * 4;
                    assert_eq!(
                        &tile.pixels[i..i + 4],
                        &reference.pixels[j..j + 4],
                        "stride={stride}, region={r:?} pixel={x},{y}"
                    );
                    changed += usize::from(old.pixels[i..i + 4] != tile.pixels[i..i + 4]);
                }
            }
        }
    }
    assert!(changed > 0);
    println!("{changed} corrected edge pixels across five preview strides");
    let export = |name: &str, world: &World, sel: &Selection, style: Overlay| -> Result<_> {
        let file = tmp.path().join(name);
        export_with_overlay(world, sel, &file, &db, flat(), Some(style))?;
        Ok(image::open(file)?.into_rgba8())
    };
    let all = Selection {
        inverted: true,
        ..Selection::default()
    };
    let expect = export("reference.png", &center, &all, overlay)?;
    let actual = export("four.png", &split, &all, continuous.clone())?;
    assert_eq!(actual.dimensions(), (32, 32));
    assert!(expect == actual);
    let mut one = Selection::default();
    one.set(-1, -1, true);
    let cropped = export("one.png", &split, &one, continuous)?;
    assert_eq!(cropped.dimensions(), (16, 16));
    for (x, y, pixel) in cropped.enumerate_pixels() {
        assert_eq!(pixel, actual.get_pixel(x, y));
    }
    Ok(())
}

#[test]
fn partial_and_script_exports_never_run_unneeded_neighbour_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("split");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let mut w = Writer::create(&dir.join("r.0.0.mca"))?;
    w.push(0, 0, &fixture::chunk(0, 0, false)?)?;
    w.push(31, 0, &fixture::chunk(31, 0, false)?)?;
    w.finish()?;
    let mut w = Writer::create(&dir.join("r.1.0.mca"))?;
    w.push(0, 0, &fixture::chunk(32, 0, false)?)?;
    w.push(1023, 0, &encode(&[10, 0, 0, 7])?)?;
    w.finish()?;
    let world = World::open(&root)?;
    let db = tmp.path().join("cache.db");
    let export = |x, name: &str, overlay| {
        let mut selection = Selection::default();
        selection.set(x, 0, true);
        export_with_overlay(
            &world,
            &selection,
            &tmp.path().join(name),
            &db,
            flat(),
            Some(overlay),
        )
    };
    let overlay = Overlay::preset(Metric::InhabitedTime).continuous();
    export(0, "interior.png", overlay.clone())?;
    export(31, "edge.png", overlay.clone())?;
    let script = Overlay::preset(Metric::Script)
        .continuous()
        .with_data(r#"if x == 31 && z == 0 { return 42; } return "unselected";"#)?;
    export(31, "script.png", script)?;
    // A damaged neighbouring header must not erase the healthy preview.
    fs::write(dir.join("r.1.0.mca"), [0; 17])?;
    let tiles = Tiles::open_world(&world, &db, flat())?;
    let (image, errors) = tiles.preview_at(Region(0, 0), Some(overlay.clone()), 1)?;
    assert!(errors.is_none());
    let expected = tiles.render(Region(0, 0), Some(overlay.clone().with_smoothing(true)))?;
    assert!(image.pixels == expected.pixels);
    assert!(tiles.render(Region(0, 0), Some(overlay)).is_err());
    Ok(())
}
