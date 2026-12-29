//! Numeric flower pots keep their block entity when the plant changes.
use super::*;
use fastnbt::{ByteArray, IntArray};

fn pot(item: Value, damage: i16) -> Value {
    nbt!({"id":"minecraft:flower_pot", "x":-15, "y":48, "z":0,
        "Item":item, "Data":damage, "CustomName":"Garden",
        "mod:extra":{"seed":1234567890123i64, "flags":[1i8,0i8]}})
}

fn chunk(plant: Value, bits: u8) -> Value {
    let mut ids = vec![0; 4096];
    ids[..3].copy_from_slice(&[54, 140u8 as i8, 140u8 as i8]);
    let mut data = vec![0; 2048];
    data[0] = bits as i8;
    nbt!({"DataVersion":1343,"Level":{"xPos":-1,"zPos":0,"LightPopulated":1i8,
        "Sections":[{"Y":3i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data),
            "BlockLight":ByteArray::new(vec![0x33;2048])}],
        "HeightMap":IntArray::new(vec![49;256]),
        "TileEntities":[
            {"id":"minecraft:chest","x":-16,"y":48,"z":0,"CustomName":"Neighbor"},
            plant,
            {"id":"mod:planter","x":-14,"y":48,"z":0,"Item":"red_flower","Data":0}
        ],
        "TileTicks":[{"i":"minecraft:flower_pot","x":-15,"y":48,"z":0,"p":2,"t":9}]
    }})
}

#[test]
fn replanting_preserves_the_record_and_skips_terrain_cleanup() -> Result<()> {
    for metadata in [0x05, 0x15] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("result");
        let repeat = tmp.path().join("same");
        let original = chunk(pot(nbt!("red_flower"), 0), metadata);
        store(&src, "region", original.clone())?;
        let fields = "ReplaceBlocks=potted_poppy=potted_oxeye_daisy";
        edit(&src, &dst, fields)?;
        assert_eq!(
            read(&dst, "region")?,
            chunk(pot(nbt!("red_flower"), 8), 0x05)
        );
        edit(&dst, &repeat, fields)?;
        let file = "region/r.-1.0.mca";
        assert_eq!(fs::read(dst.join(file))?, fs::read(repeat.join(file))?);
        assert_eq!(read(&src, "region")?, original);
    }
    Ok(())
}

#[test]
fn replanting_and_removing_an_earlier_record_use_the_original_indices() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("result");
    // Versioned pots migrate a numeric Item to a qualified item name.
    let original = chunk(pot(nbt!(38i16), 0), 0x15);
    store(&src, "region", original.clone())?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="chest=air,potted_poppy=potted_dark_oak_sapling""#,
    )?;
    let result = read(&dst, "region")?;
    let actual = get(&result, "Level").unwrap();
    let before = get(&original, "Level").unwrap();
    assert_eq!(
        list(actual, "TileEntities"),
        [
            pot(nbt!("minecraft:sapling"), 5),
            list(before, "TileEntities")[2].clone()
        ]
    );
    assert_eq!(get(actual, "TileTicks"), get(before, "TileTicks"));
    assert_eq!(read(&src, "region")?, original);
    Ok(())
}
