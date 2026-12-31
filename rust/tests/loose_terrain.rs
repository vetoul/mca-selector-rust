use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    fixture,
    operations::{Changes, Edit, apply},
    query::{Progress, Query},
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn snapshot(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.insert(path.strip_prefix(root)?.to_owned(), fs::read(path)?);
            }
        }
    }
    Ok(files)
}

#[test]
fn loose_terrain_copies_only_region_files_and_owned_external_payloads() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let parent = tmp.path().join("Downloads");
    let loose = parent.join("Loose terrain");
    fs::create_dir_all(&loose)?;
    let region = Region(0, 0);
    let path = loose.join(region.name());
    let external = fixture::chunk(0, 0, true)?;
    let inline = fixture::chunk(1, 0, true)?;
    let mut writer = Writer::create(&path)?;
    writer.push(0, 123, &[0, 0, 0, 1, 0x82])?;
    writer.push(1, 456, &inline)?;
    writer.finish()?;
    // Leave a spare sector to verify that Compact actually repacks this file.
    fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(5 * 4096)?;
    fs::write(loose.join("c.0.0.mcc"), &external[5..])?;
    // Neither an inline record nor a vacant slot owns an external file.
    fs::write(loose.join("c.1.0.mcc"), b"inline neighbor")?;
    fs::write(loose.join("c.2.0.mcc"), b"orphan")?;
    fs::write(loose.join("notes.txt"), b"private")?;
    fs::write(parent.join("unrelated.zip"), b"not terrain")?;
    let poi = nbt!({"DataVersion":3465, "Sections":{}});
    for (dir, raw) in [
        ("poi", encode(&fastnbt::to_bytes(&poi)?)?),
        ("Neighbor/region", fixture::chunk(0, 0, false)?),
    ] {
        let folder = parent.join(dir);
        fs::create_dir_all(&folder)?;
        let mut writer = Writer::create(&folder.join(region.name()))?;
        writer.push(0, 789, &raw)?;
        writer.finish()?;
    }
    let before = snapshot(&parent)?;
    let world = World::open_terrain(&loose, &Progress::default())?;
    assert!(world.is_terrain_only());
    assert_eq!(world.count, 2);
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    // ReplaceBlocks uses the joint terrain/POI writer even without a POI layer.
    let changes = Changes::parse("ReplaceBlocks=stone=gold_block", false)?;
    let gold = Query::parse("Palette contains gold_block")?;
    assert!(gold.run(&world, None)?.is_empty());
    for (name, edit) in [
        ("compact", Edit::Compact),
        ("export", Edit::Export),
        ("changed", Edit::Change(&changes)),
    ] {
        let out = tmp.path().join(name);
        apply(&world, &selected, edit, &out)?;
        let dir = out.join("region");
        assert_eq!(fs::read_dir(&out)?.count(), 1, "{name}");
        assert_eq!(fs::read_dir(&dir)?.count(), 2, "{name}");
        let copy = World::open(&out)?;
        assert_eq!(copy.count, if name == "export" { 1 } else { 2 });
        let mut reader = Reader::open(&dir, region)?;
        assert_eq!(reader.slots[0].timestamp, 123);
        assert_eq!(reader.decode(0, &mut vec![], &mut vec![])?, 0x82);
        if name == "changed" {
            assert_eq!(gold.run(&copy, None)?, selected);
        } else {
            assert_eq!(fs::read(dir.join("c.0.0.mcc"))?, external[5..]);
        }
        if name != "export" {
            let mut raw = Vec::new();
            reader.raw(1, &mut raw)?;
            assert_eq!(reader.slots[1].timestamp, 456);
            assert_eq!(raw[..inline.len()], inline[..]);
        }
        if name == "compact" {
            assert_eq!(fs::metadata(dir.join(region.name()))?.len(), 4 * 4096);
        }
        assert!(snapshot(&parent)? == before, "{name} changed an input");
    }
    Ok(())
}

#[test]
fn loose_terrain_fails_closed_when_the_folder_changes_shape() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let loose = root.join("loose");
    let open = |p: &Path| World::open_terrain(p, &Progress::default());
    for folder in ["poi", "ENTITIES", "loose"] {
        let path = root.join(folder);
        fs::create_dir(&path)?;
        assert!(open(&path).is_err());
        fs::write(path.join("r.0.0.mca"), [0; 8192])?;
        if folder != "loose" {
            assert!(open(&path).is_err());
        }
    }
    let world = open(&loose)?;
    assert!(World::open(&loose).is_err());
    for child in ["poi", "entities", "region", "dimensions"] {
        let extra = loose.join(child);
        fs::create_dir(&extra)?;
        assert!(open(&loose).is_err());
        let out = root.join("copy");
        assert!(apply(&world, &Selection::default(), Edit::Compact, &out).is_err());
        assert!(!out.exists());
        fs::remove_dir(extra)?;
    }
    fs::write(loose.join("level.dat"), b"unrelated save")?;
    assert!(open(&loose).is_err());
    Ok(())
}
