use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    operations::{Edit, LinkScope, apply},
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

// Entity slot 1 has no terrain. Neither POI slot has a terrain region file.
const FILES: [(&str, Region, &[usize]); 3] = [
    ("region", Region(0, 0), &[0]),
    ("entities", Region(0, 0), &[1, 3]),
    ("poi", Region(1, 0), &[0, 1]),
];

fn select(xs: &[i32]) -> Selection {
    let mut selection = Selection::default();
    for &x in xs {
        selection.set(x, 0, true);
    }
    selection
}

fn check_output(src: &Path, out: &Path, selected: &Selection, export: bool) -> Result<()> {
    for (layer, region, _) in FILES {
        let mut original = Reader::open(&src.join(layer), region)?;
        let keep = selected.mask(region);
        let expected = original
            .mask
            .intersect(if export { keep } else { keep.inverted() });
        if expected.is_empty() {
            assert!(!out.join(layer).join(region.name()).exists());
            continue;
        }
        let mut result = Reader::open(&out.join(layer), region)?;
        assert_eq!(result.mask, expected, "{layer}");
        for i in expected.indices() {
            let (mut a, mut b) = (vec![], vec![]);
            original.raw(i, &mut a)?;
            result.raw(i, &mut b)?;
            assert_eq!(a, b, "{layer} slot {i}");
            assert_eq!(result.slots[i].timestamp, original.slots[i].timestamp);
        }
    }
    Ok(())
}

#[test]
fn export_and_trim_positions_with_only_entity_or_poi_records() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let mut before = Vec::new();
    for (layer, region, slots) in FILES {
        let dir = src.join(layer);
        fs::create_dir_all(&dir)?;
        let path = dir.join(region.name());
        let mut writer = Writer::create(&path)?;
        for &i in slots {
            let x = region.chunk(i).0;
            let value = nbt!({"DataVersion":3465, "layer":layer, "marker":x});
            writer.push(i, 700 + x as u32, &encode(&fastnbt::to_bytes(&value)?)?)?;
        }
        writer.finish()?;
        let bytes = fs::read(&path)?;
        before.push((path, bytes));
    }
    let world = World::open(&src)?;
    let progress = Default::default();
    assert!(!world.has_selected_sidecars(&select(&[0]), &progress)?);
    for x in [1, 32] {
        assert!(
            world.has_selected_sidecars(&select(&[x]), &progress)?,
            "chunk {x}"
        );
    }
    assert!(!world.has_selected_sidecars(&Selection::default(), &progress)?);
    assert!(!world.has_selected_sidecars(&select(&[2, 34, 64]), &progress)?);

    let selected = select(&[1, 32]);
    assert_eq!(world.count_selected(&selected), 0);
    let mut inverted = select(&[0, 1, 3]);
    inverted.inverted = true;
    assert!(world.has_selected_sidecars(&inverted, &progress)?);
    inverted.set(32, 0, false);
    inverted.set(33, 0, false);
    assert!(!world.has_selected_sidecars(&inverted, &progress)?);
    assert_eq!(progress.phase(), mca_selector::operations::Phase::Waiting);

    for (name, edit) in [
        ("export", Edit::Export),
        ("delete", Edit::Delete),
        ("linked", Edit::DeleteLinked(LinkScope::Nearby)),
        ("dimension", Edit::DeleteLinked(LinkScope::Dimension)),
    ] {
        let out = tmp.path().join(name);
        let export = matches!(edit, Edit::Export);
        apply(&world, &selected, edit, &out)?;
        for (path, bytes) in &before {
            assert_eq!(fs::read(path)?.as_slice(), bytes.as_slice());
        }
        check_output(&src, &out, &selected, export)?;
    }
    Ok(())
}
