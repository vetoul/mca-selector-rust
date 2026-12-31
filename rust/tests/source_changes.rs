//! All mutations here simulate updates to disposable sources only.
use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Edit, apply},
    region::Writer,
    selection::Selection,
    world::{World, WorldPathError},
};
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

fn all() -> Selection {
    Selection {
        inverted: true,
        ..Default::default()
    }
}

fn refused(world: &World, edit: Edit, output: &Path, changed: &Path) -> Result<()> {
    refused_selection(world, &all(), edit, output, changed)
}

fn refused_selection(
    world: &World,
    selection: &Selection,
    edit: Edit,
    output: &Path,
    changed: &Path,
) -> Result<()> {
    let err = apply(world, selection, edit, output).expect_err("stale edit was published");
    assert!(format!("{err:#}").contains("Reload the world"), "{err:#}");
    let Some(WorldPathError::Changed(path)) = err.downcast_ref::<WorldPathError>() else {
        panic!("Missing the changed file in {err:#}");
    };
    // The removed file itself may no longer canonicalize.
    assert_eq!(
        *path,
        changed
            .parent()
            .unwrap()
            .canonicalize()?
            .join(changed.file_name().unwrap())
    );
    assert!(!output.exists());
    for entry in fs::read_dir(output.parent().unwrap())? {
        assert!(
            !entry?
                .file_name()
                .to_string_lossy()
                .starts_with(".mca-stage-")
        );
    }
    Ok(())
}

#[test]
fn detect_additions_removals_and_same_size_changes_in_all_layers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("generated");
    let dst = tmp.path().join("output");
    fixture::generate(&src, 1, false)?;
    for layer in ["region", "entities", "poi"] {
        let dir = src.join(layer);
        fs::create_dir_all(&dir)?;
        let path = dir.join("r.-2.1.mca");
        let before = World::open(&src)?;
        let mut w = Writer::create(&path)?;
        w.push(31, 7, &fixture::chunk(-33, 32, false)?)?;
        w.finish()?;
        refused(&before, Edit::Delete, &dst, &path)?;
        let loaded = World::open(&src)?;
        let f = fs::File::options().write(true).open(&path)?;
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))?;
        drop(f);
        refused(&loaded, Edit::Compact, &dst, &path)?;
        let loaded = World::open(&src)?;
        fs::remove_file(&path)?;
        refused(&loaded, Edit::Export, &dst, &path)?;
    }
    let loaded = World::open(&src)?;
    fs::write(src.join("level.dat"), b"changed metadata")?;
    refused(&loaded, Edit::Delete, &dst, &src.join("level.dat"))?;
    Ok(())
}

#[test]
fn identify_external_additions_and_removals_among_unchanged_neighbors() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("base");
    let dst = tmp.path().join("output");
    fs::create_dir_all(root.join("region"))?;
    for layer in ["region", "entities", "poi"] {
        let dir = root.join(layer);
        fs::create_dir_all(&dir)?;
        for x in [-1, 2] {
            fs::write(dir.join(format!("c.{x}.5.mcc")), b"unchanged")?;
        }
        // Exercise an insertion and removal before, between and after the
        // unchanged entries. Their sorted positions differ from file order.
        for x in [-3, 0, 10] {
            let path = dir.join(format!("c.{x}.5.mcc"));
            let before = World::open(&root)?;
            fs::write(&path, b"new sidecar")?;
            refused(&before, Edit::Compact, &dst, &path)?;
            let with_file = World::open(&root)?;
            fs::remove_file(&path)?;
            refused(&with_file, Edit::Compact, &dst, &path)?;
        }
    }
    Ok(())
}

#[test]
fn import_checks_both_sources_and_external_payloads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source/region");
    let base = tmp.path().join("base");
    let dst = tmp.path().join("out");
    fs::create_dir_all(&src)?;
    fs::create_dir_all(base.join("region"))?;
    let mut w = Writer::create(&src.join("r.0.0.mca"))?;
    w.push(0, 13, &[0, 0, 0, 1, 130])?;
    w.finish()?;
    let payload = src.join("c.0.0.mcc");
    fs::write(&payload, &fixture::chunk(0, 0, false)?[5..])?;
    let source = World::open(&src)?;
    let world = World::open(&base)?;
    fs::write(&payload, &fixture::chunk(0, 0, true)?[5..])?;
    refused(
        &world,
        Edit::Import {
            source: &source,
            overwrite: false,
        },
        &dst,
        &payload,
    )?;
    let refreshed = World::open(&src)?;
    let edit = || Edit::Import {
        source: &refreshed,
        overwrite: false,
    };
    // A destination previously indexed as empty must never replace new chunks.
    let mut w = Writer::create(&base.join("region/r.0.0.mca"))?;
    w.push(0, 27, &fixture::chunk(0, 0, false)?)?;
    w.finish()?;
    refused(&world, edit(), &dst, &base.join("region/r.0.0.mca"))?;
    let current = World::open(&base)?;
    apply(&current, &all(), edit(), &dst)?;
    assert_eq!(
        fs::read(base.join("region/r.0.0.mca"))?,
        fs::read(dst.join("region/r.0.0.mca"))?
    );
    Ok(())
}

#[test]
fn a_mask_change_is_detected_even_if_file_length_and_time_are_restored() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("src/region");
    fs::create_dir_all(&dir)?;
    let file = dir.join("r.0.0.mca");
    let mut w = Writer::create(&file)?;
    w.push(0, 45, &fixture::chunk(0, 0, false)?)?;
    w.finish()?;
    let loaded = World::open(&dir)?;
    let stamp = file.metadata()?.modified()?;
    let mut bytes = fs::read(&file)?;
    bytes.copy_within(0..4, 4);
    bytes[..4].fill(0);
    fs::write(&file, &bytes)?;
    fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(stamp)?;
    assert_eq!(file.metadata()?.modified()?, stamp);
    refused(&loaded, Edit::Delete, &tmp.path().join("out"), &file)?;
    assert_eq!(fs::read(file)?, bytes);
    Ok(())
}

// Exercise an offline tool that writes in place, then restores the write
// time. Use a real timestamp update in the region header, keeping occupancy
// and the file size identical. Run on a filesystem with change timestamps.
#[cfg(any(windows, unix))]
#[test]
fn restored_mtime_does_not_hide_an_edit() -> Result<()> {
    use mca_selector::query::{FilterIndex, Progress, Query};
    use std::{
        io::{Seek, SeekFrom, Write},
        sync::Arc,
    };
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("generated");
    let dst = tmp.path().join("output");
    fs::create_dir_all(&src)?;
    let change = |path: &Path, offset: u64| -> Result<()> {
        let before = Arc::new(World::open(&src)?);
        let cache = FilterIndex::default();
        let filter = Query::parse("Timestamp = 7")?;
        let select = |world| cache.select(&filter, world, None, &Progress::default());
        let previous = select(&before)?;
        assert!(cache.bytes() > 0);
        let meta = path.metadata()?;
        std::thread::sleep(Duration::from_millis(20));
        let mut file = fs::File::options().write(true).open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(&42u32.to_be_bytes())?;
        drop(file);
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(meta.modified()?)?;
        assert_eq!(path.metadata()?.modified()?, meta.modified()?);
        assert_eq!(path.metadata()?.len(), meta.len());
        let error = select(&before).expect_err("stale index reused");
        assert!(matches!(
            error.downcast_ref::<WorldPathError>(),
            Some(WorldPathError::Changed(_))
        ));
        let reload = Arc::new(World::open(&src)?);
        let current = select(&reload)?;
        assert_eq!(current, filter.run(&reload, None)?);
        if path == src.join("region/r.-1.0.mca") {
            assert!(previous.contains(-32, 0));
            assert!(!current.contains(-32, 0));
        }
        refused(&before, Edit::Compact, &dst, path)
    };
    for layer in ["region", "entities", "poi"] {
        let dir = src.join(layer);
        fs::create_dir_all(&dir)?;
        let path = dir.join("r.-1.0.mca");
        let mut region = Writer::create(&path)?;
        region.push(0, 7, &fixture::chunk(-32, 0, false)?)?;
        region.finish()?;
        change(&path, 4096)?;
        let path = dir.join("c.-32.0.mcc");
        fs::write(&path, [0; 8])?;
        change(&path, 0)?;
    }
    let level = src.join("level.dat");
    fs::write(&level, [0; 8])?;
    change(&level, 0)
}

#[cfg(windows)]
mod hard_links {
    use super::*;
    use mca_selector::region::encode_as;
    use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};

    enum Operation {
        Delete,
        Import,
        Export,
    }

    fn changed_entities(external: bool, operation: Operation) -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        fs::create_dir_all(src.join("region"))?;
        let mut terrain = Writer::create(&src.join("region/r.0.0.mca"))?;
        terrain.push(0, 7, &fixture::chunk(0, 0, false)?)?;
        terrain.finish()?;
        let mut other = Writer::create(&src.join("region/r.1.0.mca"))?;
        other.push(0, 7, &fixture::chunk(32, 0, false)?)?;
        other.finish()?;

        let dir = src.join("entities");
        fs::create_dir(&dir)?;
        let region = dir.join("r.0.0.mca");
        let mut writer = Writer::create(&region)?;
        let nbt = fastnbt::to_bytes(&fastnbt::nbt!({
            "DataVersion":3465, "Position":[I;0,0],
            "Entities":[{"id":"minecraft:pig","Pos":[0.5,64.0,0.5]}]
        }))?;
        let path = if external {
            writer.push(0, 7, &[0, 0, 0, 1, 128 | 3])?;
            let payload = dir.join("c.0.0.mcc");
            fs::write(&payload, nbt)?;
            payload
        } else {
            writer.push(0, 7, &encode_as(&nbt, 3)?)?;
            region
        };
        writer.finish()?;
        let alias = tmp.path().join("alias");
        if let Err(e) = fs::hard_link(&path, &alias) {
            if matches!(
                e.raw_os_error().map(|n| n as u32),
                Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
            ) {
                return Ok(());
            }
            return Err(e.into());
        }
        let before = World::open(&src)?;
        let modified = alias.metadata()?.modified()?;
        // Only the other link sees the write. NTFS can keep reporting the
        // original directory entry's old change time despite the new mob.
        let mut bytes = fs::read(&alias)?;
        let id = bytes.windows(3).position(|s| s == b"pig").unwrap();
        bytes[id..id + 3].copy_from_slice(b"cow");
        std::thread::sleep(Duration::from_millis(25));
        fs::write(&alias, &bytes)?;
        fs::File::options()
            .write(true)
            .open(&alias)?
            .set_modified(modified)?;

        let dst = tmp.path().join("output");
        match operation {
            Operation::Export => {
                let mut selected = Selection::default();
                selected.set(32, 0, true);
                refused_selection(&before, &selected, Edit::Export, &dst, &path)?;
                // Reload should recover without having to touch the old
                // source path manually or remove its other hard link.
                apply(&World::open(&src)?, &selected, Edit::Export, &dst)?;
                assert_eq!(World::open(&dst)?.count, 1);
            }
            Operation::Import => {
                let base = tmp.path().join("base");
                fs::create_dir_all(base.join("region"))?;
                let edit = Edit::Import {
                    source: &before,
                    overwrite: false,
                };
                refused(&World::open(&base)?, edit, &dst, &path)?;
            }
            Operation::Delete => refused(&before, Edit::Delete, &dst, &path)?,
        }
        assert_eq!(fs::read(&path)?, bytes);
        assert_eq!(path.metadata()?.modified()?, modified);
        Ok(())
    }

    #[test]
    fn delete_rejects_an_entity_region_changed_through_a_hard_link() -> Result<()> {
        changed_entities(false, Operation::Delete)
    }

    #[test]
    fn import_rejects_an_external_entity_changed_through_a_hard_link() -> Result<()> {
        changed_entities(true, Operation::Import)
    }

    #[test]
    fn delete_rejects_an_external_entity_changed_through_a_hard_link() -> Result<()> {
        changed_entities(true, Operation::Delete)
    }

    #[test]
    fn export_rechecks_unread_regions_and_external_records() -> Result<()> {
        changed_entities(false, Operation::Export)?;
        changed_entities(true, Operation::Export)
    }
}
