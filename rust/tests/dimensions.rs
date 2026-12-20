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
