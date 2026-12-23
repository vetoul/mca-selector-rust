use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Edit, apply},
    selection::Selection,
    world::World,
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
