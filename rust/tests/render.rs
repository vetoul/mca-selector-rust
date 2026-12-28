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
fn first_view_can_open_the_same_empty_cache_from_multiple_workers() -> Result<()> {
    use std::sync::Barrier;
    let tmp = tempfile::tempdir()?;
    let start = Barrier::new(8);
    for i in 0..6 {
        let path = tmp.path().join(format!("new-{i}.sqlite"));
        let open = || -> Result<()> {
            start.wait();
            let _connection = Tiles::open(tmp.path(), &path, Display::default())?;
            Ok(())
        };
        std::thread::scope(|scope| -> Result<()> {
            let workers = (0..8).map(|_| scope.spawn(open)).collect::<Vec<_>>();
            for worker in workers {
                worker.join().unwrap()?;
            }
            Ok(())
        })?;
        let db = rusqlite::Connection::open(&path)?;
        assert_eq!(
            db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?,
            "wal"
        );
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
    }
    Ok(())
}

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
fn image_selection_keeps_vacant_edges_and_skips_missing_files() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        tiles::export_with_overlay,
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("world");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.-1.-1.mca"))?;
    writer.push(1023, 8, &fixture::chunk(-1, -1, true)?)?;
    writer.finish()?;
    let world = World::open(&root)?;
    let db = tmp.path().join("cache");
    let render = |name: &str, selection: &Selection, overlay| -> Result<_> {
        let output = tmp.path().join(name);
        export_with_overlay(&world, selection, &output, &db, Display::default(), overlay)?;
        Ok(image::open(&output)?.into_rgba8())
    };
    let selected = Selection::read(b"-1;-1\n0;0;0;0\n".as_slice())?;
    let overlay = Overlay::preset(Metric::Entities).with_smoothing(true);
    for (name, style, vacant) in [("map.png", None, 0), ("entities.png", Some(overlay), 128)] {
        let img = render(name, &selected, style)?;
        assert_eq!(img.dimensions(), (528, 528));
        assert_eq!(img.get_pixel(0, 0)[3], vacant);
        assert_eq!(img.get_pixel(511, 511)[3], 255);
        assert_eq!(img.get_pixel(527, 527)[3], 0);
    }
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    assert_eq!(render("all.png", &all, None)?.dimensions(), (16, 16));
    let mut missing = Selection::default();
    missing.set(0, 0, true);
    let blank = render("blank.png", &missing, None)?;
    assert_eq!(blank.dimensions(), (16, 16));
    assert!(blank.pixels().all(|p| p[3] == 0));
    for x in [16384, i32::MAX] {
        missing.set(x, 0, true);
        assert!(render("invalid.png", &missing, None).is_err());
    }
    assert!(render("invalid.png", &Selection::default(), None).is_err());
    assert!(!tmp.path().join("invalid.png").exists());
    Ok(())
}

#[test]
fn cache_actions_respect_dimensions_inversion_and_all_view_variants() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("tiles.sqlite");
    let path = tmp.path().join("world_%");
    let other = tmp.path().join("world_A");
    let mut sel = Selection::default();
    sel.set(0, 0, true);
    let mut inverted = sel.clone();
    inverted.inverted = true;
    for folder in [&path, &other] {
        let dir = folder.join("region");
        fs::create_dir_all(&dir)?;
        for x in [0, 1] {
            let r = Region(x, 0);
            let mut w = Writer::create(&dir.join(r.name()))?;
            w.push(0, 71, &fixture::chunk(x * 32, 0, true)?)?;
            w.finish()?;
        }
    }
    let world = World::open(&path)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let view = Display::default();
    assert_eq!(Tiles::warm(&world, &db, view, &all)?, 2);
    assert_eq!(
        Tiles::warm(
            &world,
            &db,
            Display {
                shading: false,
                ..view
            },
            &sel
        )?,
        1
    );
    assert_eq!(Tiles::warm(&World::open(&other)?, &db, view, &sel)?, 1);
    let mut cache = Tiles::open(&path, &db, view)?;
    assert_eq!(cache.clear(&sel)?, 2);
    assert_eq!(cache.clear(&sel)?, 0);
    assert_eq!(cache.clear(&inverted)?, 1);
    assert_eq!(cache.clear(&all)?, 0);
    assert_eq!(Tiles::open(&other, &db, view)?.clear(&all)?, 1);
    Ok(())
}

#[test]
fn zoom_32_cache_reads_only_sampled_chunks_but_checks_the_entire_header() -> Result<()> {
    use mca_selector::cache_export::export_cache;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("source");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let region = Region(-2, -1);
    let path = dir.join(region.name());
    let mut writer = Writer::create(&path)?;
    // Chunk order is unrelated to the pixel grid. Missing external chunks
    // with an odd X or Z do not contribute to the coarsest level.
    for i in [990, 1, 64, 32, 2, 1023, 0] {
        let (x, z) = region.chunk(i);
        if x % 2 == 0 && z % 2 == 0 {
            writer.push(i, 31, &fixture::chunk(x, z, true)?)?;
        } else {
            writer.push(i, 32, &[0, 0, 0, 1, 130])?;
        }
    }
    writer.finish()?;
    let original = fs::read(&path)?;
    let world = World::open(&root)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let export = |name: &str, zoom| {
        export_cache(
            &world,
            &all,
            &temp.path().join(name),
            Display::default(),
            zoom,
        )
    };
    assert_eq!(export("coarse", Some(32))?, 1);
    let cache = fs::read_dir(temp.path().join("coarse"))?
        .next()
        .unwrap()?
        .path();
    let tile = image::open(cache.join("32/r.-2.-1.png"))?.into_rgba8();
    assert_eq!(tile.dimensions(), (16, 16));
    for (x, z, pixel) in tile.enumerate_pixels() {
        let occupied = matches!((x, z), (0, 0) | (1, 0) | (0, 1) | (15, 15));
        assert_eq!(pixel[3] != 0, occupied, "pixel {x},{z}");
    }
    for (name, zoom) in [("all", None), ("finer", Some(16))] {
        assert!(export(name, zoom).is_err());
        assert!(!temp.path().join(name).exists());
    }
    assert_eq!(fs::read(&path)?, original);

    // A missing external payload at a sampled position is still fatal.
    let mut swapped = original.clone();
    for i in 0..4 {
        swapped.swap(i, i + 4);
    }
    fs::write(&path, &swapped)?;
    assert!(export("missing", Some(32)).is_err());
    assert!(!temp.path().join("missing").exists());
    assert_eq!(fs::read(&path)?, swapped);

    // Invalid sectors in even an unsampled slot must stop publication.
    let mut invalid = original;
    invalid[4..8].copy_from_slice(&[0, 0, 1, 1]);
    fs::write(&path, &invalid)?;
    assert!(export("invalid", Some(32)).is_err());
    assert!(!temp.path().join("invalid").exists());
    assert_eq!(fs::read(&path)?, invalid);
    Ok(())
}

#[test]
fn exported_png_cache_preserves_coverage_at_every_zoom() -> Result<()> {
    use mca_selector::cache_export::export_cache;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("source");
    fixture::generate(&root, 1, true)?;
    let world = World::open(&root)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let view = Display::default();
    let cache = temp.path().join("cache");
    assert!(export_cache(&world, &all, &cache, view, Some(3)).is_err());
    assert!(export_cache(&world, &all, &root.join("invalid"), view, None).is_err());
    assert!(!cache.exists());
    assert_eq!(export_cache(&world, &all, &cache, view, None)?, 6);
    assert!(export_cache(&world, &all, &cache, view, None).is_err());
    let namespace = fs::read_dir(&cache)?.next().unwrap()?.file_name();
    assert_eq!(namespace.len(), 32);
    let mut preview = Tiles::open(&root, &temp.path().join("preview.sqlite"), view)?;
    let layer =
        mca_selector::overlay::Overlay::preset(mca_selector::overlay::Metric::InhabitedTime);
    let region = Region(0, 0);
    for invalid in [0, 3, 32, usize::MAX] {
        assert!(preview.render_at(region, None, invalid).is_err());
    }
    for zoom in [1, 2, 4, 8, 16, 32] {
        let name = format!("{zoom}/r.0.0.png");
        let tiled = image::open(cache.join(&namespace).join(&name))?.into_rgba8();
        assert_eq!(tiled.dimensions(), (512 / zoom, 512 / zoom));
        assert!(tiled.pixels().all(|p| p[3] == 255));
        if zoom <= 16 {
            let stride = zoom as usize;
            let rendered = preview.render_at(region, None, stride)?;
            assert!(
                rendered.pixels == *tiled.as_raw(),
                "preview mismatch at zoom {zoom}"
            );
            let painted = preview.render_at(region, Some(layer.clone()), stride)?;
            let values = painted.values.unwrap();
            let width = 512 / stride;
            for (i, p) in painted.pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, z) = (i % width / (16 / stride), i / width / (16 / stride));
                let value = (x * 193 + z * 317) % 12000;
                assert_eq!(values[z * 32 + x], value as i64);
                let color = layer.color(value as i64).to_le_bytes();
                for c in 0..3 {
                    let expected = (rendered.pixels[i * 4 + c] as f32 * 0.32
                        + color[c] as f32 * 0.68)
                        .round() as u8;
                    assert!(
                        p[c].abs_diff(expected) <= 1,
                        "different tint at {x},{z} zoom {zoom}"
                    );
                }
                assert_eq!(p[3], 255);
            }
            assert!(preview.render_at(region, None, stride)?.pixels == rendered.pixels);
        }
        if zoom >= 4 {
            let single = temp.path().join(format!("single-{zoom}"));
            assert_eq!(
                export_cache(&world, &all, &single, view, Some(zoom as usize))?,
                1
            );
            let second = image::open(single.join(&namespace).join(&name))?.into_rgba8();
            assert!(tiled == second, "inconsistent at zoom {zoom}");
        }
    }
    assert_eq!(preview.clear(&all)?, 5);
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
fn activity_preview_tracks_external_files_across_zoom_and_range_changes() -> Result<()> {
    use mca_selector::overlay::{Metric, Overlay};
    use mca_selector::tiles::PreviewSession;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("region");
    fs::create_dir(&dir)?;
    let region = Region(0, 0);
    let mut writer = Writer::create(&dir.join(region.name()))?;
    writer.push(0, 88, &[0, 0, 0, 1, 130])?;
    writer.finish()?;
    let path = dir.join("c.0.0.mcc");
    let tiles = Tiles::open(root, &root.join("cache"), Display::default())?;
    let session = PreviewSession::default();
    session
        .rows
        .focus_sources(&[(region, mca_selector::selection::Mask::FULL)]);
    let check = |stride, max, ticks| -> Result<()> {
        let overlay = Overlay::parse(Metric::InhabitedTime, "0", max, None)?;
        let (tile, errors) =
            tiles.preview_tracked(region, Some(overlay.clone()), stride, &session)?;
        assert!(errors.is_none());
        let strict = tiles.render_at(region, Some(overlay), stride)?;
        assert_eq!(tile.pixels, strict.pixels);
        assert_eq!(tile.values, strict.values);
        assert_eq!(tile.values.unwrap()[0], ticks);
        Ok(())
    };
    fs::write(&path, &fixture::chunk(0, 0, false)?[5..])?;
    check(16, "12000", 0)?;
    check(1, "600", 0)?;
    fs::write(&path, &fixture::chunk(1, 0, true)?[5..])?;
    check(1, "600", 193)?;
    check(16, "12000", 193)?;
    fs::remove_file(&path)?;
    let (broken, errors) = tiles.preview_tracked(
        region,
        Some(Overlay::preset(Metric::InhabitedTime)),
        1,
        &session,
    )?;
    assert!(errors.unwrap().slots.contains(0));
    assert_eq!(broken.values.unwrap()[0], 0);
    fs::write(&path, &fixture::chunk(2, 0, false)?[5..])?;
    check(1, "600", 386)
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
    assert!(tiles.preview_at(r, None, 1)?.1.unwrap().slots.contains(0));
    assert!(tiles.tile(r).is_err());
    fs::write(&path, &fixture::chunk(0, 0, false)?[5..])?;
    let (restored, damage) = tiles.preview_at(r, None, 1)?;
    assert!(damage.is_none());
    assert!(restored.pixels == flat);
    Ok(())
}

#[test]
fn stream_sparse_negative_map_across_strip_and_region_boundaries() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("region");
    fs::create_dir(&dir)?;
    let mut s = Selection::default();
    // More occupied columns than workers, with gaps and a final chunk
    // row that spills out of the first 16 MiB strip (513 chunks wide).
    let points = [
        (-1, -1),
        (0, 0),
        (2, 17),
        (35, 31),
        (74, 3),
        (127, 31),
        (221, 14),
        (290, 31),
        (383, 30),
        (511, 31),
        (511, 64),
    ];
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
    let world = World::open(root)?;
    let render = |threads, label| -> Result<_> {
        let out = root.join(format!("sparse-{label}.png"));
        let db = root.join(format!("cache-{threads}"));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?
            .install(|| export_image(&world, &s, &out, &db, Display::default()))?;
        Ok(fs::read(out)?)
    };
    let parallel = render(4, "parallel")?;
    assert!(parallel == render(1, "serial")?);
    assert!(parallel == render(4, "cached")?);
    let im = image::load_from_memory(&parallel)?.into_rgba8();
    assert_eq!(im.dimensions(), (8208, 1056));
    // The empty region row must not retain pixels from the recycled strip.
    assert!(
        im.rows()
            .skip(528)
            .take(512)
            .flatten()
            .all(|p| p.0 == [0; 4])
    );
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
    // The cave floor is sand at Y=15. Java applies the cave altitude
    // adjustment (15 / 4) * 4 even when surface shading is disabled.
    let mut floor = sand.clone();
    for channel in &mut floor[..3] {
        *channel = channel.saturating_add(12);
    }
    assert_eq!(sample(VerticalView::Caves(64))?, floor);
    assert_eq!(sample(VerticalView::Below(24))?, sand);
    assert_eq!(sample(VerticalView::Layer(17))?, vec![0; 4]);
    fs::write(&path, vec![0u8; 8192])?;
    assert_eq!(sample(VerticalView::Surface)?, vec![0; 4]);
    Ok(())
}
#[test]
fn path_overlay_reads_literal_names_and_rejects_trailing_bytes() -> Result<()> {
    use mca_selector::overlay::{Metric, Overlay};

    let temp = tempfile::tempdir()?;
    let region = temp.path().join("region");
    fs::create_dir_all(&region)?;
    let read = |bytes: &[u8]| -> Result<i64> {
        let mut writer = Writer::create(&region.join("r.0.0.mca"))?;
        writer.push(0, 1, &encode(bytes)?)?;
        writer.finish()?;
        let overlay = Overlay::preset(Metric::Path).with_data("region/__fastnbt_key")?;
        Ok(overlay.read(temp.path(), Region(0, 0))?[0])
    };
    let mut raw = b"\x0a\0\0\x01\0\x0d__fastnbt_key\x09\0".to_vec();
    assert_eq!(read(&raw)?, 9);
    fs::remove_file(region.join("r.0.0.mca"))?;
    raw.push(1);
    let error = read(&raw).unwrap_err();
    assert!(format!("{error:#}").contains("trailing NBT data"));
    Ok(())
}

#[test]
fn custom_overlay_data_reads_paths_counts_and_export_pixels() -> Result<()> {
    use fastnbt::{LongArray, nbt};
    use mca_selector::{
        overlay::{Metric, Overlay},
        tiles::export_with_overlay,
    };
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("map");
    for layer in ["region", "poi", "entities"] {
        let dir = root.join(layer);
        fs::create_dir_all(&dir)?;
        let mut w = Writer::create(&dir.join("r.0.0.mca"))?;
        match layer {
            "region" => {
                w.push(0, 1, &fixture::chunk(0, 0, false)?)?;
                w.push(1, 1, &fixture::chunk(1, 0, false)?)?;
                let data = nbt!({"DataVersion":3465,"xPos":2,"zPos":0,"yPos":-4,"Status":"minecraft:full",
                    "sections":[{"Y":3i8,"block_states":{"palette":[{"Name":"minecraft:stone"},{"Name":"minecraft:water"}],
                    "data":LongArray::new(vec![17;256])},"biomes":{"palette":["minecraft:plains"]}}]});
                w.push(2, 1, &encode(&fastnbt::to_bytes(&data)?)?)?;
            }
            "poi" => w.push(
                1,
                1,
                &encode(&fastnbt::to_bytes(
                    &nbt!({"Sections":{"1":{"Records":[{"pos":[I;1,-23,4]}]}}}),
                )?)?,
            )?,
            _ => w.push(
                0,
                1,
                &encode(&fastnbt::to_bytes(
                    &nbt!({"Entities":[{"custom/name":15i64,"Damage":-2.25,"[x]":41,"[1]":42,"weight.size":43}]}),
                )?)?,
            )?,
        }
        w.finish()?;
    }
    let r = Region(0, 0);
    for (path, expected) in [
        ("region/sections/[0]/Y", [3, 3, 3]),
        ("region/sections/[0]/block_states/palette.size", [1, 1, 2]),
        ("poi/Sections/1/Records/[0]/pos/[1]", [0, -23, 0]),
        ("entities/Entities/[0]/Damage", [-2, 0, 0]),
        (r"entities/Entities/[0]/custom\/name", [15, 0, 0]),
        ("entities/Entities/[2]/Health", [0, 0, 0]),
        ("region/sections/0/Y", [0, 0, 0]),
        ("poi/Sections/[1]/Records.size", [0, 0, 0]),
        ("entities/Entities/[0]/[x]", [41, 0, 0]),
        (r"entities/Entities/[0]/\[1]", [42, 0, 0]),
        (r"entities/Entities/[0]/weight\.size", [43, 0, 0]),
    ] {
        let overlay = Overlay::preset(Metric::Path).with_data(path)?;
        assert_eq!(&overlay.read(&root, r)?[..3], expected, "{path}");
    }
    for path in [
        "foo/root",
        "poi/",
        "region/sections/[2147483648]",
        "entities//id",
    ] {
        assert!(
            Overlay::preset(Metric::Path).with_data(path).is_err(),
            "{path}"
        );
    }
    assert_eq!(Metric::parse("Custom")?, Metric::Path);
    let blocks = Overlay::preset(Metric::Blocks).with_data("sand, minecraft:water,water")?;
    assert_eq!(&blocks.read(&root, r)?[..3], [4096, 0, 512]);
    let db = temp.path().join("tiles");
    let display = Display::default();
    let image = Tiles::open(&root, &db, display)?.render(r, Some(blocks.clone()))?;
    assert_eq!(&image.values.unwrap()[..3], [4096, 0, 512]);
    let output = temp.path().join("blocks.png");
    let mut s = Selection::default();
    for x in 0..3 {
        s.set(x, 0, true);
    }
    export_with_overlay(
        &World::open(&root)?,
        &s,
        &output,
        &db,
        display,
        Some(blocks),
    )?;
    let png = image::open(output)?.to_rgba8();
    assert_eq!(png.dimensions(), (48, 16));
    for row in 0..16 {
        assert_eq!(
            &png.as_raw()[row * 192..(row + 1) * 192],
            &image.pixels[row * 2048..row * 2048 + 192]
        );
    }
    Ok(())
}

#[test]
fn distant_views_evict_old_previews_without_displacing_detail() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("large");
    fixture::generate(&root, 1, false)?;
    let db = tmp.path().join("map.sqlite");
    let mut cache = Tiles::open(&root, &db, Display::default())?;
    let region = Region(0, 0);
    let detail = cache.tile(region)?;
    let overview = cache.render_at(region, None, 16)?.pixels;
    let mut sql = rusqlite::Connection::open(&db)?;
    let tx = sql.transaction()?;
    {
        let mut add=tx.prepare("INSERT OR REPLACE INTO previews(world,x,z,stamp,data) VALUES('other',?1,0,'time',X'01')")?;
        for x in 0..8192 {
            add.execute([x])?;
        }
        add.execute([1])?;
    }
    tx.commit()?;
    let counts = || -> rusqlite::Result<(i64, i64)> {
        sql.query_row(
            "SELECT (SELECT count(*) FROM tiles),(SELECT count(*) FROM previews)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    };
    assert_eq!(counts()?, (1, 8191));
    assert_eq!(
        sql.query_row(
            "SELECT count(*) FROM previews WHERE world <> 'other' OR x = 0",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(detail, cache.tile(region)?);
    assert_eq!(overview, cache.render_at(region, None, 16)?.pixels);
    assert_eq!(counts()?, (1, 8192));
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    assert_eq!(cache.clear(&selection)?, 2);
    assert_eq!(counts()?, (0, 8191));
    Ok(())
}

#[test]
fn disk_order_does_not_change_terrain_or_filtered_overlays() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        query::Query,
        region::Reader,
    };
    let tmp = tempfile::tempdir()?;
    let first = tmp.path().join("sequential");
    fixture::generate(&first, 1, true)?;
    let scattered = tmp.path().join("scattered");
    let dir = scattered.join("region");
    fs::create_dir_all(&dir)?;
    let r = Region(0, 0);
    let mut reader = Reader::open(&first.join("region"), r)?;
    let mut writer = Writer::create(&dir.join(r.name()))?;
    let mut data = Vec::new();
    // An odd multiplier is a bijection modulo the 1024 logical slots.
    for n in 0..1024 {
        let i = (n * 317 + 11) % 1024;
        reader.raw(i, &mut data)?;
        writer.push(i, reader.slots[i].timestamp, &data)?;
    }
    writer.finish()?;
    let cache = tmp.path().join("cache");
    let a = Tiles::open(&first, &cache, Display::default())?;
    let b = Tiles::open(&scattered, &cache, Display::default())?;
    for stride in [1, 2, 4, 8, 16] {
        let render = |tiles: &Tiles| {
            tiles.render_at(r, Some(Overlay::preset(Metric::InhabitedTime)), stride)
        };
        let (linear, shuffled) = (render(&a)?, render(&b)?);
        assert!(linear.values == shuffled.values);
        assert!(linear.pixels == shuffled.pixels, "stride {stride}");
    }
    let query = Query::parse("Circle contains 8;9;5 OR InhabitedTime < 1200")?;
    let a = query.run(&World::open(&first)?, None)?;
    let b = query.run(&World::open(&scattered)?, None)?;
    assert_eq!(a, b);
    Ok(())
}

#[test]
fn wide_sparse_image_preserves_each_selected_pixel_across_strip_edges() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("world");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let mut selected = Selection::default();
    // A partial first region row, a short final strip, two runs on
    // the same scanline and 16 completely empty columns of regions.
    for (r, slots) in [
        (Region(-9, -1), vec![34, 35, 39, 63, 957, 995, 997]),
        (Region(8, -1), vec![32, 129, 927, 991, 1022, 1023]),
    ] {
        let mut writer = Writer::create(&dir.join(r.name()))?;
        for slot in slots {
            let (x, z) = r.chunk(slot);
            selected.set(x, z, true);
            writer.push(slot, 1, &fixture::chunk(x, z, true)?)?;
        }
        writer.finish()?;
    }
    let db = tmp.path().join("cache");
    let dest = tmp.path().join("wide.png");
    export_image(
        &World::open(&root)?,
        &selected,
        &dest,
        &db,
        Display::default(),
    )?;
    let png = image::open(dest)?.into_rgba8();
    assert_eq!(png.dimensions(), ((18 * 32 - 2) * 16, 31 * 16));
    let cache = Tiles::open(&root, &db, Default::default())?;
    let mut visible = 0;
    for (&r, mask) in &selected.regions {
        let tile = cache.tile(r)?;
        for i in mask.indices() {
            let (x, z) = r.chunk(i);
            for line in 0..16 {
                let src = ((i / 32 * 16 + line) * 512 + i % 32 * 16) * 4;
                let dst = (((z + 31) as usize * 16 + line) * png.width() as usize
                    + (x + 286) as usize * 16)
                    * 4;
                assert_eq!(&png.as_raw()[dst..dst + 64], &tile[src..src + 64]);
                visible += tile[src..src + 64]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] != 0)
                    .count();
            }
        }
    }
    assert!(visible > 0);
    assert_eq!(png.pixels().filter(|p| p[3] != 0).count(), visible);
    Ok(())
}

#[test]
fn script_overlay_evaluates_only_selected_chunks_during_image_export() -> Result<()> {
    use mca_selector::{
        overlay::{Metric, Overlay},
        tiles::export_with_overlay,
    };
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("source");
    fixture::generate(&root, 1, true)?;
    let w = World::open(&root)?;
    let db = dir.path().join("cache.db");
    let mut selected = Selection::default();
    let script = Overlay::preset(Metric::Script)
        .with_smoothing(true)
        .with_data(r#"if x == 3 && z == 7 { return 42; } return "unselected";"#)?;
    let write = |selection: &Selection, name: &str| {
        export_with_overlay(
            &w,
            selection,
            &dir.path().join(name),
            &db,
            Default::default(),
            Some(script.clone()),
        )
    };
    selected.set(3, 7, true);
    write(&selected, "one.png")?;
    selected.set(4, 7, true);
    assert!(write(&selected, "two.png").is_err());
    assert!(!dir.path().join("two.png").exists());
    Ok(())
}

#[test]
fn partial_previews_mark_bad_slots_without_polluting_exports_or_cache() -> Result<()> {
    use mca_selector::overlay::{Metric, Overlay};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("copy");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let r = Region(-1, 2);
    let path = dir.join(r.name());
    let mut w = Writer::create(&path)?;
    // Physical order differs from the header. Both decompression and NBT
    // parsing can fail before or after a healthy chunk is read.
    w.push(3, 70, &encode(&[10, 0, 0, 7])?)?;
    w.push(1, 71, &fixture::chunk(-31, 64, true)?)?;
    w.push(1023, 72, &[0, 0, 0, 1, 130])?;
    w.push(0, 73, &[0, 0, 0, 3, 2, 255, 255])?;
    w.push(64, 74, &fixture::chunk(-32, 66, true)?)?;
    w.finish()?;
    let before = fs::read(&path)?;
    let db = tmp.path().join("tiles.db");
    let tiles = Tiles::open(&root, &db, Display::default())?;
    for stride in [1, 2, 4, 8, 16] {
        for overlay in [
            None,
            Some(Overlay::preset(Metric::Timestamp)),
            Some(Overlay::preset(Metric::InhabitedTime).with_smoothing(true)),
        ] {
            // The continuous heatmap adds half-opacity tint over empty cells.
            let empty_alpha = if overlay.as_ref().is_some_and(|o| o.smooth) {
                128
            } else {
                0
            };
            let (image, damage) = tiles.preview_at(r, overlay, stride)?;
            let damage = damage.unwrap();
            assert_eq!(damage.slots.indices().collect::<Vec<_>>(), [0, 3, 1023]);
            assert!(damage.first_error.starts_with("-32, 64"));
            let pixel = |slot: usize| {
                let index = ((slot / 32) * (16 / stride) * (512 / stride)
                    + (slot % 32) * (16 / stride))
                    * 4;
                &image.pixels[index..index + 4]
            };
            for i in [0, 3, 1023] {
                assert_eq!(pixel(i), [255, 74, 99, 255]);
            }
            assert_eq!(pixel(2)[3], empty_alpha);
            for i in [1, 64] {
                assert_eq!(pixel(i)[3], 255);
                assert_ne!(pixel(i), pixel(0));
            }
        }
        assert!(tiles.render_at(r, None, stride).is_err());
    }
    let conn = rusqlite::Connection::open(&db)?;
    for table in ["tiles", "previews"] {
        assert_eq!(
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                .get::<_, i64>(0))?,
            0
        );
    }
    let output = tmp.path().join("bad.png");
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    assert!(export_image(&World::open(&root)?, &all, &output, &db, Display::default()).is_err());
    assert!(!output.exists());
    assert_eq!(fs::read(path)?, before);
    Ok(())
}

#[test]
fn all_unreadable_slots_are_distinct_from_empty_or_invalid_regions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir_all(&dir)?;
    let tiles = Tiles::open(tmp.path(), &tmp.path().join("db"), Display::default())?;
    let r = Region(0, 0);
    let mut w = Writer::create(&dir.join(r.name()))?;
    w.push(3, 3, &encode(&[10])?)?;
    w.push(99, 99, &[0, 0, 0, 1, 130])?;
    w.finish()?;
    let (rendered, damage) = tiles.preview_at(r, None, 16)?;
    assert_eq!(damage.unwrap().slots.indices().collect::<Vec<_>>(), [3, 99]);
    assert_eq!(
        rendered
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] != 0)
            .count(),
        2
    );
    assert!(tiles.tile(r).is_err());
    let empty = Region(1, 0);
    Writer::create(&dir.join(empty.name()))?.finish()?;
    let (rendered, damage) = tiles.preview_at(empty, None, 16)?;
    assert!(damage.is_none());
    assert!(rendered.pixels.iter().all(|v| *v == 0));
    fs::write(dir.join("r.2.0.mca"), b"invalid header")?;
    assert!(tiles.preview_at(Region(2, 0), None, 16).is_err());
    Ok(())
}

#[cfg(any(windows, unix))]
#[test]
fn restored_mtime_invalidates_detail_and_overview_tiles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir(root.join("region"))?;
    let path = root.join("region/r.0.0.mca");
    let color = |file: &std::path::Path, name: &str| -> Result<()> {
        let mut w = Writer::create(file)?;
        let chunk = fastnbt::nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"yPos":0,
            "sections":[{"Y":0i8, "block_states":{"palette":[{"Name":name}]},
                        "biomes":{"palette":["minecraft:plains"]}}]});
        w.push(0, 7, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
        w.finish()?;
        Ok(())
    };
    color(&path, "minecraft:stone")?;
    let meta = path.metadata()?;
    let db = root.join("db");
    let sample = |db: &std::path::Path| -> Result<Vec<Vec<u8>>> {
        let tiles = Tiles::open(root, db, Display::default())?;
        [1, 16]
            .into_iter()
            .map(|stride| {
                let image = tiles.render_at(Region(0, 0), None, stride)?;
                Ok(image.pixels[..4].to_vec())
            })
            .collect()
    };
    let stone = sample(&db)?;
    assert_eq!(stone, sample(&db)?);
    let tmp_file = root.join("replacement");
    color(&tmp_file, "minecraft:sand")?;
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&path, fs::read(tmp_file)?)?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(meta.modified()?)?;
    assert_eq!(meta.len(), path.metadata()?.len());
    assert_eq!(meta.modified()?, path.metadata()?.modified()?);
    let expected = sample(&root.join("fresh"))?;
    assert!(stone.iter().zip(&expected).all(|(old, new)| old != new));
    assert_eq!(sample(&db)?, expected);
    Ok(())
}
