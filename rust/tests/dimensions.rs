use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Edit, apply},
    region::{LAYERS, Reader, Writer, encode},
    selection::{Region, Selection},
    world::{Overrides, World},
};
use std::fs;
#[test]
fn dimension_edit_keeps_other_dimensions_and_metadata() -> Result<()> {
    let work = tempfile::tempdir()?;
    let path = work.path().join("save");
    fixture::generate(&path, 1, true)?;
    let source = path.join("region/r.0.0.mca");
    for dir in ["DIM-1", "DIM1", "dimensions/test/sky/moon"] {
        let region = path.join(dir).join("region");
        fs::create_dir_all(&region)?;
        fs::copy(&source, region.join("r.0.0.mca"))?;
    }
    let moon = World::open_dimension(&path, Some("test:sky/moon"))?;
    assert_eq!(moon.dimensions.len(), 4);
    assert_eq!(
        World::open_dimension(&path, Some("the_nether"))?
            .root
            .file_name()
            .unwrap(),
        "DIM-1"
    );
    assert!(World::open_dimension(&path, Some("../outside")).is_err());
    let mut selected = Selection::default();
    selected.set(2, 3, true);
    let dst = work.path().join("edited");
    apply(&moon, &selected, Edit::Delete, &dst)?;
    assert_eq!(
        World::open_dimension(&dst, Some("test:sky/moon"))?.count,
        1023
    );
    assert_eq!(World::open(&dst)?.count, 1024);
    assert!(fs::read(&source)? == fs::read(dst.join("DIM1/region/r.0.0.mca"))?);
    assert_eq!(
        fs::read(path.join("level.dat"))?,
        fs::read(dst.join("level.dat"))?
    );
    assert!(apply(&moon, &selected, Edit::Delete, &path.join("nested")).is_err());
    Ok(())
}

#[test]
fn nested_dimensions_keep_independent_layers_across_region_boundaries() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let save = temp.path().join("save");
    let sky = "dimensions/test/sky";
    let moon = "dimensions/test/sky/moon";
    let mut selected = Selection::default();
    let mut originals = Vec::new();
    for x in [-1, 0] {
        selected.set(x, -1, true);
        let (region, kept_slot) = Region::at(x, -2);
        for layer in LAYERS {
            let dir = save.join(moon).join(layer);
            fs::create_dir_all(&dir)?;
            let file = dir.join(region.name());
            let mut writer = Writer::create(&file)?;
            for z in [-2, -1] {
                let raw = match layer {
                    "region" => fixture::chunk(x, z, false)?,
                    "entities" => encode(&fastnbt::to_bytes(&fastnbt::nbt!({
                        "Position": [I; x, z], "Entities": []
                    }))?)?,
                    _ => encode(&fastnbt::to_bytes(&fastnbt::nbt!({"Sections": {}}))?)?,
                };
                writer.push(Region::at(x, z).1, 123, &raw)?;
            }
            writer.finish()?;
            let other = save.join(sky).join(layer);
            fs::create_dir_all(&other)?;
            fs::copy(&file, other.join(region.name()))?;
            originals.push((region, kept_slot, layer, fs::read(file)?));
        }
    }
    // Backups inside layer folders are not additional dimensions.
    for layer in LAYERS {
        fs::create_dir_all(save.join(sky).join(layer).join("backup/region"))?;
    }
    let chosen = World::open_dimension(&save, Some("test:sky/moon"))?;
    assert_eq!(chosen.count, 4);
    assert_eq!(chosen.dimensions.len(), 2);
    let dst = temp.path().join("edited");
    apply(&chosen, &selected, Edit::Delete, &dst)?;
    assert_eq!(World::open_dimension(&dst, Some("test:sky/moon"))?.count, 2);
    assert_eq!(World::open_dimension(&dst, Some("test:sky"))?.count, 4);
    for (region, kept_slot, layer, bytes) in originals {
        for path in [save.join(moon), save.join(sky), dst.join(sky)] {
            assert!(fs::read(path.join(layer).join(region.name()))? == bytes);
        }
        let kept = Reader::open(&dst.join(moon).join(layer), region)?;
        assert_eq!(kept.mask.indices().collect::<Vec<_>>(), [kept_slot]);
    }
    Ok(())
}

#[test]
fn split_inputs_cannot_take_layers_from_a_nested_dimension() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let save = temp.path();
    let sky = save.join("dimensions/test/sky");
    let moon = sky.join("moon");
    for dir in [&sky, &moon] {
        fs::create_dir_all(dir.join("region"))?;
    }
    let poi = moon.join("poi");
    fs::create_dir(&poi)?;
    let result = World::open_layers(
        save,
        Some("test:sky"),
        Overrides {
            poi: Some(&poi),
            ..Default::default()
        },
    );
    assert!(result.unwrap_err().to_string().contains("overlaps"));
    Ok(())
}

#[test]
fn legacy_mod_folders_are_discovered_and_edited_in_isolation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let save = temp.path().join("save");
    fixture::generate(&save, 1, false)?;
    let filename = "region/r.0.0.mca";
    let sample = fs::read(save.join(filename))?;
    for name in ["DIM-42", "DIM7", "DIM00", "DIM1", "dimensions/test/sky"] {
        let folder = save.join(name);
        fs::create_dir_all(folder.join("region"))?;
        fs::write(folder.join(filename), &sample)?;
    }
    for name in ["DIM", "DIM-", "DIM+7", "DIM7-copy", "DIM１", "DIM--7"] {
        fs::create_dir_all(save.join(name).join("region"))?;
    }
    fs::create_dir(save.join("DIM8"))?;
    fs::write(save.join("DIM9"), b"ordinary file")?;
    let original = World::open(&save)?;
    let names: Vec<_> = original
        .dimensions
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "minecraft:overworld",
            "minecraft:the_end",
            "test:sky",
            "DIM-42",
            "DIM00",
            "DIM7",
        ]
    );
    for id in ["DIM-42", "DIM7", "DIM00"] {
        let chosen = World::open_dimension(&save, Some(id))?;
        assert_eq!(chosen.root, save.join(id).canonicalize()?);
        assert_eq!(chosen.count, 1024);
    }
    for missing in ["DIM8", "DIM9", "DIM+7", "DIM7-copy", "../DIM7"] {
        assert!(World::open_dimension(&save, Some(missing)).is_err());
    }
    let world = World::open_dimension(&save, Some("DIM-42"))?;
    let mut selection = Selection::default();
    selection.set(1, 2, true);
    let out = temp.path().join("edited");
    apply(&world, &selection, Edit::Delete, &out)?;
    let changed = World::open_dimension(&out, Some("DIM-42"))?;
    assert_eq!(changed.count, 1023);
    assert_eq!(changed.count_selected(&selection), 0);
    assert_eq!(fs::read(save.join("DIM-42").join(filename))?, sample);
    for name in ["", "DIM7", "DIM00", "DIM1", "dimensions/test/sky"] {
        assert_eq!(fs::read(out.join(name).join(filename))?, sample);
    }
    assert_eq!(fs::read(out.join("DIM9"))?, b"ordinary file");
    assert_eq!(
        fs::read(out.join("level.dat"))?,
        fs::read(save.join("level.dat"))?
    );
    Ok(())
}

#[test]
fn a_save_with_only_a_numeric_dimension_can_open() -> Result<()> {
    let root = tempfile::tempdir()?;
    let region = root.path().join("DIM2147483647/region");
    fs::create_dir_all(&region)?;
    fs::write(region.join("r.0.0.mca"), [0; 8192])?;
    let world = World::open(root.path())?;
    assert_eq!(world.dimensions[world.dimension].0, "DIM2147483647");
    assert_eq!(world.layers.region, region.canonicalize()?);
    Ok(())
}

#[test]
fn recorded_dimension_stays_on_disk_when_its_picker_name_changes() -> Result<()> {
    use mca_selector::query::Progress;
    let temp = tempfile::tempdir()?;
    for (name, old) in [
        ("overworld", ""),
        ("the_nether", "DIM-1"),
        ("the_end", "DIM1"),
    ] {
        let base = temp.path().join(name);
        let key = format!("dimensions/minecraft/{name}");
        let modern = base.join(&key);
        let legacy = base.join(old);
        std::fs::create_dir_all(modern.parent().unwrap())?;
        fixture::generate(&modern, 1, false)?;
        let first = World::open_dimension(&base, Some(name))?;
        let id = format!("minecraft:{name}");
        assert_eq!(first.dimensions[first.dimension].0, id);
        assert_eq!(first.stored_dimension(), key);
        let open = |key: &str, path| {
            World::reopen_layers(&base, key, path, Default::default(), &Progress::default())
        };
        assert_eq!(open(&id, None)?.root, first.root);
        fs::create_dir_all(legacy.join("region"))?;
        let old_region = legacy.join("region/r.0.0.mca");
        fs::write(&old_region, b"unreadable sibling")?;
        let second = open(first.stored_dimension(), Some(&first.root))?;
        assert_eq!(second.root, first.root);
        assert_eq!(second.count, 1024);
        assert_eq!(second.dimensions[second.dimension].0, key);
        assert_eq!(open(&key, None)?.root, first.root);
        assert!(
            open(&id, None)
                .err()
                .unwrap()
                .to_string()
                .contains("world paths changed")
        );
        fs::write(&old_region, [0; 8192])?;
        let older = World::open_dimension(&base, Some(name))?;
        assert_eq!(open(&id, Some(&older.root))?.count, 0);
        assert!(open(&key, Some(&older.root)).is_err());
        fs::rename(legacy.join("region"), legacy.join("offline"))?;
        assert!(open(&id, Some(&older.root)).is_err());
        assert_eq!(open(&key, Some(&first.root))?.root, first.root);
        fs::rename(legacy.join("offline"), legacy.join("region"))?;
        fs::rename(modern.join("region"), modern.join("offline"))?;
        assert!(open(&key, Some(&first.root)).is_err());
    }
    Ok(())
}

#[test]
fn mixed_layout_keeps_both_copies_and_never_redirects_a_modern_path() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("mixed");
    fixture::generate(&base, 1, false)?;
    let file = "region/r.0.0.mca";
    let sample = fs::read(base.join(file))?;
    for (name, legacy) in [
        ("overworld", ""),
        ("the_end", "DIM1"),
        ("the_nether", "DIM-1"),
    ] {
        let old = base.join(legacy);
        let modern = base.join("dimensions/minecraft").join(name);
        fs::create_dir_all(old.join("region"))?;
        fs::create_dir_all(modern.join("region"))?;
        if !legacy.is_empty() {
            fs::write(old.join(file), [0; 8192])?;
        }
        fs::write(modern.join(file), &sample)?;
    }
    let first = World::open(&base)?;
    assert_eq!(first.dimensions.len(), 6);
    assert_eq!(first.root, base.canonicalize()?);
    assert_eq!(World::open(&base.join("region"))?.root, first.root);
    for (name, legacy) in [
        ("overworld", ""),
        ("the_end", "DIM1"),
        ("the_nether", "DIM-1"),
    ] {
        let key = format!("dimensions/minecraft/{name}");
        let old = World::open_dimension(&base, Some(name))?;
        assert_eq!(old.root, base.join(legacy).canonicalize()?);
        let modern = World::open_dimension(&base, Some(&key))?;
        assert_eq!(modern.root, base.join(&key).canonicalize()?);
        assert_eq!(modern.dimensions[modern.dimension].0, key);
    }
    let target = "dimensions/minecraft/the_nether";
    let world = World::open_dimension(&base, Some(target))?;
    let dst = temp.path().join("copy");
    let mut selection = Selection::default();
    selection.set(4, 4, true);
    apply(&world, &selection, Edit::Delete, &dst)?;
    assert_eq!(World::open_dimension(&dst, Some(target))?.count, 1023);
    for (_, path) in &first.dimensions {
        let rel = path.strip_prefix(&first.base)?;
        if rel != std::path::Path::new(target) {
            assert_eq!(
                fs::read(dst.join(rel).join(file))?,
                fs::read(path.join(file))?
            );
        }
    }
    assert_eq!(fs::read(world.root.join(file))?, sample);
    fs::rename(base.join("DIM-1"), base.join("retired"))?;
    assert_eq!(World::open_dimension(&base, Some(target))?.root, world.root);
    fs::rename(dst.join(target), dst.join("retired"))?;
    assert!(World::open_dimension(&dst, Some(target)).is_err());
    assert!(World::open_dimension(&dst, Some("dimensions/minecraft/../../DIM-1")).is_err());
    Ok(())
}

#[test]
fn modern_layout_opens_overworld_by_default() -> Result<()> {
    let work = tempfile::tempdir()?;
    let path = work.path().join("save");
    fixture::generate(&path, 1, false)?;
    let dim = path.join("dimensions/minecraft/overworld");
    fs::create_dir_all(&dim)?;
    fs::rename(path.join("region"), dim.join("region"))?;
    let world = World::open(&path)?;
    assert_eq!(world.count, 1024);
    assert_eq!(world.root, dim.canonicalize()?);
    Ok(())
}

#[test]
fn direct_dimension_paths_retain_identity_but_never_expand_the_copy() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("save");
    fixture::generate(&base, 1, false)?;
    for (name, id) in [
        ("DIM-1", "minecraft:the_nether"),
        ("DIM1", "minecraft:the_end"),
        ("DIM7", "DIM7"),
        ("DIM-42", "DIM-42"),
        ("dimensions/test/sky/moon", "test:sky/moon"),
        ("dimensions/minecraft/the_nether", "minecraft:the_nether"),
    ] {
        let dir = base.join(name);
        let layer = dir.join("region");
        fs::create_dir_all(&layer)?;
        fs::copy(base.join("region/r.0.0.mca"), layer.join("r.0.0.mca"))?;
        for input in [&dir, &layer] {
            let w = World::open(input)?;
            assert_eq!(w.dimensions[w.dimension].0, id);
            assert_eq!(w.base, dir.canonicalize()?);
            assert_eq!(w.root, w.base);
            assert_eq!(w.dimensions.len(), 1);
            assert_eq!(World::open_dimension(input, Some(id))?.root, w.root);
        }
    }
    let dir = base.join("DIM-1");
    let direct = World::open(&dir)?;
    let dst = temp.path().join("copy");
    let mut selected = Selection::default();
    selected.set(2, 3, true);
    apply(&direct, &selected, Edit::Delete, &dst)?;
    assert_eq!(World::open(&dst)?.count, 1023);
    assert!(!dst.join("level.dat").exists());
    assert!(!dst.join("DIM1").exists());
    assert_eq!(World::open(&dir)?.count, 1024);
    assert_eq!(World::open(&base)?.count, 1024);
    Ok(())
}

#[test]
fn full_saves_named_like_dimensions_are_still_worlds() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let outer = temp.path().join("outer");
    fixture::generate(&outer, 1, false)?;
    for dir in ["DIM-1", "DIM7", "dimensions/test/world"] {
        let path = outer.join(dir);
        fs::create_dir_all(path.parent().unwrap())?;
        fixture::generate(&path, 1, false)?;
        let w = World::open(&path)?;
        assert_eq!(w.dimensions[w.dimension].0, "minecraft:overworld");
    }
    Ok(())
}

#[test]
fn detached_folders_do_not_infer_a_dimension_from_their_name_alone() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for name in ["DIM1", "DIM-1", "DIM-42", "dimensions/example/archive"] {
        let root = temp.path().join(name);
        fs::create_dir_all(root.join("region"))?;
        let w = World::open(&root)?;
        assert_eq!(w.dimensions[w.dimension].0, "minecraft:overworld");
        assert!(World::open_dimension(&root, Some("the_end")).is_err());
    }
    Ok(())
}
