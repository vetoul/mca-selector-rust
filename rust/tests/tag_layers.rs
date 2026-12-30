//! All edits target freshly generated records and publish to separate folders.
use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    operations::{Edit, apply},
    region::{Reader, Writer, encode_as},
    selection::{Region, Selection},
    tags::{Document, Mutation},
    world::World,
};
use std::{fs, path::Path};

fn select(x: i32, z: i32) -> Selection {
    let mut selection = Selection::default();
    selection.set(x, z, true);
    selection
}

fn seed(root: &Path, layer: &str, slots: &[usize], version: i32) -> Result<()> {
    let dir = root.join(layer);
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    for &slot in slots {
        let value = nbt!({"DataVersion":version, "marker":slot as i32});
        writer.push(
            slot,
            700 + slot as u32,
            &encode_as(&fastnbt::to_bytes(&value)?, 4)?,
        )?;
    }
    writer.finish()
}

fn record(root: &Path, layer: &str, slot: usize) -> Result<(u32, Vec<u8>)> {
    let mut reader = Reader::open(&root.join(layer), Region(0, 0))?;
    let mut raw = vec![];
    reader.raw(slot, &mut raw)?;
    Ok((reader.slots[slot].timestamp, raw))
}

#[test]
fn root_clipboard_preserves_named_records_and_nested_empty_list_types() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let out = temp.path().join("edited");
    // A named compound R with box.list (an empty list of Int) and k = 7.
    let list = b"\x09\0\x04list\x03\0\0\0\0\0";
    let raw = [
        b"\x0a\0\x01R\x0a\0\x03box".as_slice(),
        list,
        b"\x03\0\x01k\0\0\0\x07\0",
    ]
    .concat();
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    writer.push(0, 707, &encode_as(&raw, 4)?)?;
    writer.finish()?;
    for layer in ["poi", "entities"] {
        seed(&src, layer, &[1], 4000)?;
    }
    let snapshot = |layer: &str| fs::read(src.join(layer).join("r.0.0.mca")).unwrap();
    let layers = ["region", "poi", "entities"];
    let before = layers.map(snapshot);
    let world = World::open(&src)?;
    let selected = select(0, 0);
    let mut doc = Document::open(&world, &selected)?;
    let root = doc.copy_root("region")?;
    let nested = doc.copy_tag("region", &["box".into()])?;
    let scalar = doc.copy_tag("region", &["k".into()])?;
    assert!(root.is_compound() && nested.is_compound() && !scalar.is_compound());
    assert!(doc.copy_root("poi").is_err());
    assert!(doc.paste_root("poi", &scalar).is_err());
    assert!(doc.paste_root("region", &nested).is_err());
    assert!(doc.paste_root("other", &root).is_err());
    assert!(!doc.has_root("poi") && !doc.dirty());
    doc.remove_root("region")?;
    doc.paste_root("region", &root)?;
    assert!(!doc.dirty());
    assert_eq!(doc.edit_bytes(), 0);
    doc.change("region", &["k".into()], Mutation::Set("44"))?;
    doc.paste_root("entities", &root)?;
    doc.paste_root("poi", &nested)?;
    assert_eq!(doc.layers().collect::<Vec<_>>(), layers);
    apply(&world, &selected, Edit::Tags(&doc), &out)?;
    assert_eq!(layers.map(snapshot), before);
    let decode = |layer: &str| -> Result<Vec<u8>> {
        let mut data = Vec::new();
        Reader::open(&out.join(layer), Region(0, 0))?.decode(0, &mut Vec::new(), &mut data)?;
        assert_eq!(record(&src, layer, 1)?, record(&out, layer, 1)?);
        Ok(data)
    };
    assert_eq!(decode("entities")?, raw);
    assert_eq!(decode("poi")?, [b"\x0a\0\0".as_slice(), list].concat());
    let mut saved = Document::open(&World::open(&out)?, &selected)?;
    assert_eq!(*saved.get("region", &["k".into()])?, nbt!(44));
    for key in ["Unknown", "Unknown1"] {
        saved.paste_tag("region", &[], None, &root)?;
        assert_eq!(*saved.get("region", &[key.into(), "k".into()])?, nbt!(7));
        let path = [key.into(), "box".into(), "list".into()];
        assert!(
            saved
                .change("region", &path, Mutation::Insert("", "1L"))
                .is_err()
        );
        saved.change("region", &path, Mutation::Insert("", "1"))?;
    }
    Ok(())
}

#[test]
fn edit_three_roots_together_and_preserve_neighbor_records() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let out = temp.path().join("edited");
    seed(&src, "region", &[0, 1], 4000)?;
    seed(&src, "entities", &[0, 1], 4000)?;
    seed(&src, "poi", &[1], 4000)?;
    let layers = ["region", "entities", "poi"];
    let snapshot = |layer: &str| fs::read(src.join(layer).join("r.0.0.mca")).unwrap();
    let before = layers.map(snapshot);
    let world = World::open(&src)?;
    let selected = select(0, 0);
    let mut doc = Document::open(&world, &selected)?;
    let original = doc.clone();
    assert!(doc.create_root("region").is_err());
    assert!(doc.create_root("unknown").is_err());
    assert!(doc.remove_root("poi").is_err());
    doc.create_root("poi")?;
    assert!(doc.dirty());
    doc.remove_root("poi")?;
    assert!(!doc.dirty());
    assert_eq!(doc.edit_bytes(), 0);
    doc.create_root("poi")?;
    assert_eq!(
        doc.layers().collect::<Vec<_>>(),
        ["region", "poi", "entities"]
    );
    doc.change("poi", &[], Mutation::Insert("Sections", "{}"))?;
    doc.remove_root("entities")?;
    doc.change("region", &["marker".into()], Mutation::Set("44"))?;
    assert!(original.has_root("entities") && !original.has_root("poi") && !original.dirty());
    apply(&world, &selected, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &selected)?;
    assert_eq!(saved.layers().collect::<Vec<_>>(), ["region", "poi"]);
    assert_eq!(*saved.get("poi", &[])?, nbt!({"Sections":{}}));
    assert_eq!(*saved.get("region", &["marker".into()])?, nbt!(44));
    for layer in layers {
        assert_eq!(record(&src, layer, 1)?, record(&out, layer, 1)?);
    }
    let (stamp, raw) = record(&out, "region", 0)?;
    assert_eq!((stamp, raw[4]), (700, 4));
    let (stamp, raw) = record(&out, "poi", 0)?;
    assert!(stamp > 0);
    assert_eq!(raw[4], 2);
    assert_eq!(layers.map(snapshot), before);
    Ok(())
}

#[test]
fn create_absent_files_and_reopen_sidecar_only_slots() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let out = temp.path().join("entities");
    let second = temp.path().join("terrain");
    seed(&src, "region", &[0], 4000)?;
    let world = World::open(&src)?;
    let selected = select(-33, 63);
    let mut doc = Document::open(&world, &selected)?;
    assert!(doc.layers().next().is_none());
    doc.create_root("entities")?;
    doc.change("entities", &[], Mutation::Insert("Position", "[I;-33,63]"))?;
    apply(&world, &selected, Edit::Tags(&doc), &out)?;
    assert!(!src.join("entities").exists());
    assert!(out.join("entities/r.-2.1.mca").is_file());
    assert!(!out.join("region/r.-2.1.mca").exists());
    let copy = World::open(&out)?;
    let mut reopened = Document::open(&copy, &selected)?;
    assert_eq!(
        *reopened.get("entities", &[])?,
        nbt!({"Position":[I;-33,63]})
    );
    reopened.create_root("region")?;
    reopened.change("region", &[], Mutation::Insert("xPos", "-33"))?;
    reopened.change("region", &[], Mutation::Insert("zPos", "63"))?;
    reopened.remove_root("entities")?;
    apply(&copy, &selected, Edit::Tags(&reopened), &second)?;
    assert!(!second.join("entities/r.-2.1.mca").exists());
    let saved = Document::open(&World::open(&second)?, &selected)?;
    assert_eq!(*saved.get("region", &[])?, nbt!({"xPos":-33,"zPos":63}));
    assert!(!saved.has_root("entities"));
    Ok(())
}

#[test]
fn removing_the_last_terrain_record_preserves_both_other_layers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    for layer in ["region", "poi", "entities"] {
        seed(&src, layer, &[0], 4000)?;
    }
    let world = World::open(&src)?;
    assert!(Document::open(&world, &select(i32::MAX, 0)).is_err());
    let selected = select(0, 0);
    let mut doc = Document::open(&world, &selected)?;
    doc.remove_root("region")?;
    let out = temp.path().join("copy");
    apply(&world, &selected, Edit::Tags(&doc), &out)?;
    assert!(!out.join("region/r.0.0.mca").exists());
    assert!(src.join("region/r.0.0.mca").exists());
    let reopened = Document::open(&World::open(&out)?, &selected)?;
    assert_eq!(reopened.layers().collect::<Vec<_>>(), ["poi", "entities"]);
    for layer in reopened.layers() {
        let path = Path::new(layer).join("r.0.0.mca");
        assert_eq!(fs::read(src.join(&path))?, fs::read(out.join(path))?);
    }
    Ok(())
}

#[test]
fn stale_removal_recreation_and_new_slot_conflicts_never_publish() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    seed(&src, "region", &[0], 4000)?;
    seed(&src, "entities", &[0], 4000)?;
    let selected = select(0, 0);
    let mut remove = Document::open(&World::open(&src)?, &selected)?;
    let mut create = remove.clone();
    create.create_root("poi")?;
    remove.remove_root("entities")?;
    let mut recreate = remove.clone();
    recreate.create_root("entities")?;
    recreate.change("entities", &[], Mutation::Insert("new", "1b"))?;
    // A different session fills an absent slot and changes a record that
    // would be deleted. Reopen the world to exercise the document check
    // independently of the world's revision guard.
    seed(&src, "poi", &[0], 5000)?;
    let other = temp.path().join("other");
    seed(&other, "entities", &[0], 5000)?;
    fs::copy(
        other.join("entities/r.0.0.mca"),
        src.join("entities/r.0.0.mca"),
    )?;
    let world = World::open(&src)?;
    for doc in [create, remove, recreate] {
        let out = temp.path().join("rejected");
        let error = apply(&world, &selected, Edit::Tags(&doc), &out).unwrap_err();
        assert!(format!("{error:#}").contains("chunk changed"), "{error:#}");
        assert!(!out.exists());
    }
    Ok(())
}

#[test]
fn external_roots_keep_their_codec_and_only_owned_payloads_are_removed() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    seed(&src, "region", &[0, 1], 4000)?;
    let dir = src.join("entities");
    fs::create_dir(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 765, &[0, 0, 0, 1, 0x83])?;
    writer.finish()?;
    let original = fastnbt::to_bytes(&nbt!({"old":12}))?;
    fs::write(dir.join("c.0.0.mcc"), &original)?;
    fs::write(dir.join("c.1.0.mcc"), b"unrelated")?;
    let selected = select(0, 0);
    let world = World::open(&src)?;
    let mut doc = Document::open(&world, &selected)?;
    doc.remove_root("entities")?;
    let removed = temp.path().join("removed");
    apply(&world, &selected, Edit::Tags(&doc), &removed)?;
    assert!(!removed.join("entities/r.0.0.mca").exists());
    assert!(!removed.join("entities/c.0.0.mcc").exists());
    assert_eq!(fs::read(removed.join("entities/c.1.0.mcc"))?, b"unrelated");
    doc.create_root("entities")?;
    doc.change("entities", &[], Mutation::Insert("new", "14L"))?;
    let replaced = temp.path().join("replaced");
    apply(&world, &selected, Edit::Tags(&doc), &replaced)?;
    let (stamp, raw) = record(&replaced, "entities", 0)?;
    assert_eq!((stamp, raw[4]), (765, 0x83));
    let saved = Document::open(&World::open(&replaced)?, &selected)?;
    assert_eq!(*saved.get("entities", &[])?, nbt!({"new":14i64}));
    assert_eq!(fs::read(dir.join("c.0.0.mcc"))?, original);
    Ok(())
}

#[test]
fn large_new_roots_spill_to_mcc_without_overwriting_auxiliary_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dir = src.join("region");
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    writer.push(0, 1, &[0, 0, 0, 1, 0x83])?;
    writer.finish()?;
    // A reproducible, poorly compressible payload larger than 255 sectors.
    let mut seed = 1u32;
    let bytes = (0..1_200_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as i8
        })
        .collect::<Vec<_>>();
    let root = nbt!({"payload":fastnbt::ByteArray::new(bytes)});
    fs::write(dir.join("c.0.0.mcc"), fastnbt::to_bytes(&root)?)?;
    let world = World::open(&src)?;
    let selected = select(0, 0);
    let mut doc = Document::open(&world, &selected)?;
    let payload = doc.copy_tag("region", &["payload".into()])?;
    doc.create_root("poi")?;
    doc.paste_tag("poi", &[], None, &payload)?;
    let output = temp.path().join("large");
    apply(&world, &selected, Edit::Tags(&doc), &output)?;
    assert_eq!(record(&output, "poi", 0)?.1[4], 0x82);
    assert!(output.join("poi/c.0.0.mcc").is_file());
    let after = Document::open(&World::open(&output)?, &selected)?;
    assert_eq!(*after.get("poi", &[])?, root);
    assert!(!src.join("poi").exists());
    fs::create_dir(src.join("poi"))?;
    let orphan = src.join("poi/c.0.0.mcc");
    fs::write(&orphan, b"auxiliary file")?;
    let conflict = temp.path().join("conflict");
    let err = apply(&World::open(&src)?, &selected, Edit::Tags(&doc), &conflict).unwrap_err();
    assert!(format!("{err:#}").contains("conflicts"), "{err:#}");
    assert!(!conflict.exists());
    assert_eq!(fs::read(orphan)?, b"auxiliary file");
    Ok(())
}
