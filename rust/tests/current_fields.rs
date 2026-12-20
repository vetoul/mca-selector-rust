use anyhow::Result;
use mca_selector::{
    changes::fields::{CODECS, Current},
    fixture,
    operations::{Changes, Edit, apply},
    selection::{Mask, Region, Selection},
    world::World,
};

#[test]
fn current_values_use_one_present_chunk_and_preserve_long_precision() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("source");
    fixture::generate(&source, 2, false)?;
    let world = World::open(&source)?;
    let mut one = Selection::default();
    assert!(Current::read(&world, &one).is_err());
    one.set(-4, -8, true);
    one.set(9000, 9000, true);
    let current = Current::read(&world, &one)?;
    assert_eq!(current.chunk, (-4, -8));
    assert_eq!(current.value("InhabitedTime"), Some("8692"));
    assert_eq!(current.value("Timestamp"), Some("1700000796"));
    assert_eq!(current.value("Status"), Some("minecraft:full"));
    assert_eq!(current.value("Compression"), Some("ZLIB"));
    assert_eq!(current.value("LightPopulated"), None);
    one.set(0, 0, true);
    assert!(Current::read(&world, &one).is_err());
    let mut inverse = Selection {
        inverted: true,
        ..Default::default()
    };
    for r in world.regions.keys() {
        inverse.set_mask(*r, Mask::default());
    }
    inverse.set(-4, -8, true);
    assert_eq!(Current::read(&world, &inverse)?.chunk, (-4, -8));
    for codec in CODECS {
        let path = tmp.path().join(codec);
        let changes = Changes::parse(
            &format!("LastUpdate=9007199254740993,Compression={codec}"),
            false,
        )?;
        apply(&world, &inverse, Edit::Change(&changes), &path)?;
        let w = World::open(&path)?;
        let sample = Current::read(&w, &inverse)?;
        assert_eq!(sample.value("LastUpdate"), Some("9007199254740993"));
        assert_eq!(sample.value("Compression"), Some(*codec));
    }
    Ok(())
}

#[test]
fn sparse_and_inverted_lookup_match_direct_intersection() {
    let world = World {
        base: Default::default(),
        root: Default::default(),
        layers: Default::default(),
        revision: Default::default(),
        dimensions: vec![],
        dimension: 0,
        count: 2049,
        regions: [
            (Region(0, 0), Mask::FULL),
            (Region(1, 0), Mask::FULL),
            (Region(2, 0), {
                let mut m = Mask::default();
                m.set(0, true);
                m
            }),
        ]
        .into(),
    };
    let mut selection = Selection::default();
    for x in [64, 65, 32, 99, -1, 0] {
        for inverted in [false, true] {
            selection.inverted = inverted;
            let actual = world.selected(&selection);
            let mut expected = Selection::default();
            for (&r, &present) in &world.regions {
                expected.set_mask(r, present.intersect(selection.mask(r)));
            }
            assert_eq!(actual, expected);
            assert_eq!(
                world.count_selected(&selection),
                world.count_selected(&actual)
            );
        }
        selection.inverted = false;
        selection.set(x, 0, true);
    }
}
