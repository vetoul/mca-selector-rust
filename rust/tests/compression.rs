use anyhow::Result;
use mca_selector::{
    fixture,
    operations::{Changes, Edit, apply},
    query::Query,
    region::{Reader, Writer, encode_as},
    selection::{Region, Selection},
    world::World,
};
use std::fs;

#[test]
fn codecs_and_external_records_are_preserved_on_edit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    fixture::generate(&src, 1, false)?;
    let original = World::open(&src)?;
    let mut one = Selection::default();
    one.set(1, 0, true);
    for codec in [
        "ZLIB",
        "GZIP",
        "LZ4",
        "UNCOMPRESSED",
        "ZLIB_EXT",
        "GZIP_EXT",
        "LZ4_EXT",
        "UNCOMPRESSED_EXT",
    ] {
        let output = tmp.path().join(codec);
        let change = Changes::parse(
            &format!("Timestamp=12345,Compression={codec},Biome=desert,RemoveLightingInfo=true"),
            false,
        )?;
        apply(&original, &one, Edit::Change(&change), &output)?;
        let first = World::open(&output)?;
        let next = tmp.path().join(format!("{codec}-changed"));
        apply(
            &first,
            &one,
            Edit::Change(&Changes::parse("InhabitedTime=1 minute", false)?),
            &next,
        )?;
        let w = World::open(&next)?;
        let query = Query::parse(&format!(
            "Compression={codec} AND Biome contains desert AND InhabitedTime=1200 AND Timestamp=12345"
        ))?;
        assert_eq!(query.run(&w, Some(&one))?, one);
        assert_eq!(
            next.join("region/c.1.0.mcc").exists(),
            codec.ends_with("_EXT")
        );
    }
    Ok(())
}

#[test]
fn multiblock_lz4_and_corruption() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bytes: Vec<u8> = (0..225000).map(|i| (i % 241) as u8).collect();
    let mut raw = encode_as(&bytes, 4)?;
    let mut region = Writer::create(&tmp.path().join("r.0.0.mca"))?;
    region.push(0, 0, &raw)?;
    raw[22] ^= 1;
    region.push(1, 0, &raw)?;
    region.finish()?;
    let mut reader = Reader::open(tmp.path(), Region(0, 0))?;
    let mut decoded = vec![];
    reader.decode(0, &mut raw, &mut decoded)?;
    assert!(decoded == bytes);
    assert!(reader.decode(1, &mut raw, &mut decoded).is_err());
    Ok(())
}

#[test]
fn unsupported_edits_are_rejected_without_publishing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    fs::create_dir_all(src.join("region"))?;
    let mut writer = Writer::create(&src.join("region/r.0.0.mca"))?;
    let legacy =
        fastnbt::nbt!({"DataVersion":1343,"Level":{"xPos":0,"zPos":0,"InhabitedTime":1i64}});
    writer.push(0, 0, &encode_as(&fastnbt::to_bytes(&legacy)?, 3)?)?;
    writer.finish()?;
    let world = World::open(&src)?;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let out = tmp.path().join("edited");
    assert!(
        apply(
            &world,
            &all,
            Edit::Change(&Changes::parse("ForceBlend=true", false)?),
            &out
        )
        .is_err()
    );
    assert!(!out.exists());
    assert!(Changes::parse("Compression=7", false).is_err());
    Ok(())
}
