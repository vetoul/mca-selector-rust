use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    operations::{Edit, apply},
    packing::Packing,
    region::{LAYERS, Writer, encode_as},
    selection::Selection,
    tags::{Document, Mutation, keys},
    world::World,
};
use std::{fs, path::Path};

fn create(root: &Path, seed: i32) -> Result<World> {
    for layer in LAYERS {
        let dir = root.join(layer);
        fs::create_dir_all(&dir)?;
        let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
        let value = nbt!({"xPos":0,"zPos":0,"InhabitedTime":200i64,"opaque":seed,"layer":layer,
            "nested":{"list":[1,2,3],"array":[L;0,5,-7],"bytes":[B;-128,127],"ints":[I;1,2]}});
        writer.push(0, 900, &encode_as(&fastnbt::to_bytes(&value)?, 4)?)?;
        writer.finish()?;
    }
    World::open(root)
}
fn path(s: &str) -> Vec<String> {
    s.split('/').map(str::to_owned).collect()
}
fn selection() -> Selection {
    let mut sel = Selection::default();
    sel.set(0, 0, true);
    sel
}

#[test]
fn tag_changes_are_typed_atomic_and_scoped_to_one_record() -> Result<()> {
    let t = tempfile::tempdir()?;
    let w = create(&t.path().join("src"), 17)?;
    let sel = selection();
    let mut doc = Document::open(&w, &sel)?;
    assert_eq!(doc.layers().count(), 3);
    assert_eq!(
        keys(&*doc.get("region", &path("nested"))?, 1, 2),
        ["bytes", "ints"]
    );
    let original = doc.clone();
    doc.change("region", &path("InhabitedTime"), Mutation::Set("999L"))?;
    doc.change("region", &path("nested/list/2"), Mutation::Shift(-1))?;
    doc.change("region", &path("nested/list"), Mutation::Insert("", "4"))?;
    doc.change("poi", &path("nested/bytes/0"), Mutation::Remove)?;
    doc.change("poi", &path("nested/ints/0"), Mutation::Set("-1"))?;
    doc.change("entities", &path("nested/array/1"), Mutation::Set("101L"))?;
    doc.change(
        "region",
        &path("nested"),
        Mutation::Insert("custom", r#"{level:5b,name:"hello"}"#),
    )?;
    doc.change("region", &path("nested/custom"), Mutation::Rename("extra"))?;
    assert_eq!(
        *original.get("region", &path("InhabitedTime"))?,
        nbt!(200i64)
    );
    assert!(!original.dirty());
    let out = t.path().join("out");
    apply(&w, &sel, Edit::Tags(&doc), &out)?;
    let result = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(*result.get("region", &path("InhabitedTime"))?, nbt!(999i64));
    assert_eq!(
        *result.get("region", &path("nested/list"))?,
        nbt!([1, 3, 2, 4])
    );
    assert_eq!(*result.get("poi", &path("nested/bytes"))?, nbt!([B; 127]));
    assert_eq!(*result.get("poi", &path("nested/ints"))?, nbt!([I;-1,2]));
    assert_eq!(
        *result.get("entities", &path("nested/array"))?,
        nbt!([L;0,101,-7])
    );
    assert_eq!(
        *result.get("region", &path("nested/array"))?,
        nbt!([L;0,5,-7])
    );
    assert_eq!(
        *result.get("region", &path("nested/extra"))?,
        nbt!({"level":5i8,"name":"hello"})
    );
    for layer in LAYERS {
        assert_eq!(
            original.get(layer, &[])?,
            Document::open(&w, &sel)?.get(layer, &[])?
        );
    }
    Ok(())
}

#[test]
fn crossing_fields_commit_together_and_reject_invalid_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    let five = Packing::new(5, true)?;
    let array = path("nested/array");
    assert!(doc.set_bits("region", &array, five, 12, 32).is_err());
    assert!(doc.set_bits("region", &array, five, 38, 0).is_err());
    assert!(
        doc.set_bits("region", &path("nested/ints"), five, 0, 1)
            .is_err()
    );
    assert!(!doc.dirty());
    doc.set_bits("region", &array, five, 12, 15)?;
    doc.set_bits("entities", &array, Packing::new(5, false)?, 12, 31)?;
    let out = temp.path().join("out");
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(
        *saved.get("region", &array)?,
        nbt!([L;-1152921504606846976,4,-7])
    );
    assert_eq!(*saved.get("entities", &array)?, nbt!([L;0,31,-7]));
    assert_eq!(*saved.get("poi", &array)?, nbt!([L;0,5,-7]));
    assert_eq!(
        *Document::open(&src, &sel)?.get("region", &array)?,
        nbt!([L;0,5,-7])
    );
    Ok(())
}

#[test]
fn row_moves_reorder_without_swapping_or_clobbering_named_tags() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = create(&temp.path().join("source"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&src, &sel)?;
    let root_keys = keys(doc.get("region", &[])?.as_ref(), 0, 32);
    let find = |name| root_keys.iter().position(|k| k == name).unwrap();
    assert!(
        doc.move_row("region", &[], find("opaque"), Some(find("layer")))
            .is_err()
    );
    assert!(
        doc.move_row("region", &path("nested/list"), 0, None)
            .is_err()
    );
    assert!(
        doc.move_row("region", &path("nested/array"), 0, Some(4))
            .is_err()
    );
    assert!(!doc.dirty());
    doc.move_row("region", &[], find("opaque"), Some(find("nested")))?;
    assert_eq!(*doc.get("region", &path("nested/opaque"))?, nbt!(9));
    assert!(doc.get("region", &path("opaque")).is_err());
    doc.change("region", &[], Mutation::Insert("opaque", "22"))?;
    let nested = path("nested");
    let index = keys(doc.get("region", &nested)?.as_ref(), 0, 32)
        .iter()
        .position(|k| k == "opaque")
        .unwrap();
    assert!(doc.move_row("region", &nested, index, None).is_err());
    assert_eq!(*doc.get("region", &path("opaque"))?, nbt!(22));
    assert_eq!(*doc.get("region", &path("nested/opaque"))?, nbt!(9));
    doc.change("region", &path("opaque"), Mutation::Remove)?;
    doc.move_row("region", &nested, index, None)?;
    doc.move_row("region", &path("nested/list"), 0, Some(2))?;
    doc.move_row("region", &path("nested/array"), 2, Some(0))?;
    let out = temp.path().join("result");
    apply(&src, &sel, Edit::Tags(&doc), &out)?;
    let saved = Document::open(&World::open(&out)?, &sel)?;
    assert_eq!(*saved.get("region", &path("opaque"))?, nbt!(9));
    assert_eq!(*saved.get("region", &path("nested/list"))?, nbt!([2, 3, 1]));
    assert_eq!(
        *saved.get("region", &path("nested/array"))?,
        nbt!([L;-7,0,5])
    );
    Ok(())
}

#[test]
fn invalid_mutations_and_stale_inputs_do_not_publish() -> Result<()> {
    let t = tempfile::tempdir()?;
    let w = create(&t.path().join("src"), 9)?;
    let sel = selection();
    let mut doc = Document::open(&w, &sel)?;
    let original = doc.clone();
    for (at, op) in [
        ("nested/list/1", Mutation::Set("1L")),
        ("nested/list", Mutation::Insert("", "\"string\"")),
        ("nested/list/2", Mutation::Shift(1)),
        ("nested/ints/0", Mutation::Set("1L")),
        ("nested/bytes/12", Mutation::Remove),
        ("nested", Mutation::Rename("layer")),
        ("layer", Mutation::Set("[1,2")),
        ("layer", Mutation::Set("[1,3L]")),
        ("layer", Mutation::Set("}")),
    ] {
        assert!(doc.change("region", &path(at), op).is_err(), "{at}");
        assert_eq!(doc.get("region", &[])?, original.get("region", &[])?);
    }
    assert!(!doc.dirty());
    doc.change("region", &path("opaque"), Mutation::Set("7"))?;
    let replace = create(&t.path().join("different"), 55)?;
    fs::copy(
        replace.root.join("region/r.0.0.mca"),
        w.root.join("region/r.0.0.mca"),
    )?;
    let out = t.path().join("stale");
    assert!(apply(&w, &sel, Edit::Tags(&doc), &out).is_err());
    assert!(!out.exists());
    Ok(())
}
