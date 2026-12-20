use anyhow::Result;
use fastnbt::{LongArray, Value, nbt};
use mca_selector::{
    operations::{Changes, Edit, apply},
    query::get,
    region::{Reader, Writer, encode},
    selection::{Region, Selection},
    world::World,
};
use std::{fs, path::Path};

fn store(src: &Path, layer: &str, root: Value) -> Result<()> {
    let dir = src.join(layer);
    fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.-1.0.mca"))?;
    writer.push(31, 1234, &encode(&fastnbt::to_bytes(&root)?)?)?;
    writer.finish()
}
fn read(dst: &Path, layer: &str) -> Result<Value> {
    let mut reader = Reader::open(&dst.join(layer), Region(-1, 0))?;
    let mut data = vec![];
    reader.decode(31, &mut vec![], &mut data)?;
    assert_eq!(reader.slots[31].timestamp, 1234);
    Ok(fastnbt::from_bytes(&data)?)
}
fn edit(src: &Path, dst: &Path, fields: &str) -> Result<()> {
    let mut selection = Selection::default();
    selection.set(-1, 0, true);
    apply(
        &World::open(src)?,
        &selection,
        Edit::Change(&Changes::parse(fields, false)?),
        dst,
    )
}
fn list<'a>(tag: &'a Value, k: &str) -> &'a [Value] {
    let Some(Value::List(values)) = get(tag, k) else {
        panic!("no list {k}")
    };
    values
}
#[test]
fn replacement_updates_only_matching_coordinates_across_layers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let mut data = vec![0_i64; 256];
    data[0] = 1 << 12;
    let block = |x| nbt!({"x":x,"y":-16,"z":0,"id":"minecraft:barrel"});
    let old = nbt!({"DataVersion":3465,"xPos":-1,"zPos":0,"yPos":-4,"Status":"minecraft:empty",
      "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:air"},{"Name":"minecraft:barrel"}],
      "data":LongArray::new(data)},"SkyLight":[B;1,2]}],
      "block_entities":[block(-13),block(-14)],"block_ticks":[block(-13),block(-14)],
      "fluid_ticks":[block(-13)],"Heightmaps":{"WORLD_SURFACE":[L;123]},"isLightOn":1i8});
    store(&src, "region", old.clone())?;
    let poi = |x| nbt!({"pos":[I;x,-16,0],"type":"minecraft:fisherman"});
    store(
        &src,
        "poi",
        nbt!({"Sections":{"-1":{"Records":[poi(-13),poi(-14)],"Valid":1i8},"0":{"Valid":1i8}}}),
    )?;
    edit(
        &src,
        &dst,
        r#"ReplaceBlocks="barrel={Name:'minecraft:chest',Properties:{facing:'east'}};{id:'minecraft:chest',CustomName:'A,B;C',x:5}",FixStatus=1"#,
    )?;
    assert_eq!(read(&src, "region")?, old);
    let result = read(&dst, "region")?;
    assert_eq!(get(&result, "Status"), Some(&nbt!("minecraft:full")));
    assert_eq!(
        list(&result, "block_entities"),
        &[
            block(-14),
            nbt!({"id":"minecraft:chest","CustomName":"A,B;C","x":-13,"y":-16,"z":0})
        ]
    );
    assert_eq!(list(&result, "block_ticks"), &[block(-14)]);
    assert!(list(&result, "fluid_ticks").is_empty());
    assert!(get(&result, "isLightOn").is_none());
    let section = &list(&result, "sections")[0];
    assert!(get(section, "SkyLight").is_none());
    assert_eq!(
        list(get(section, "block_states").unwrap(), "palette")[1],
        nbt!({"Name":"minecraft:chest","Properties":{"facing":"east"}})
    );
    assert_eq!(
        get(&read(&dst, "poi")?, "Sections"),
        Some(&nbt!({"-1":{"Records":[poi(-14)],"Valid":0i8},"0":{"Valid":1i8}}))
    );
    Ok(())
}

#[test]
fn remap_crossing_indices_without_chaining_rules() -> Result<()> {
    for (version, padded) in [(2230, false), (2586, true)] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("src");
        let dst = temp.path().join("dst");
        let mut words = vec![0u64; if padded { 342 } else { 320 }];
        let palette = (0..19)
            .map(|i| nbt!({"Name":format!("custom:b{i}")}))
            .collect::<Vec<_>>();
        for i in 0..4096 {
            let pos = if padded {
                i / 12 * 64 + i % 12 * 5
            } else {
                i * 5
            };
            for b in 0..5 {
                words[(pos + b) / 64] |= ((((i % 19) >> b) & 1) as u64) << ((pos + b) % 64);
            }
        }
        let words = LongArray::new(words.into_iter().map(|w| w as i64).collect());
        store(
            &src,
            "region",
            nbt!({"DataVersion":version,"Level":{"xPos":-1,"zPos":0,"Sections":[{"Y":0i8,"Palette":palette,"BlockStates":words}]}}),
        )?;
        edit(
            &src,
            &dst,
            r#"ReplaceBlocks="'custom:b0'=custom:b1,custom:b1=custom:b2""#,
        )?;
        let copy = read(&dst, "region")?;
        let sec = &list(get(&copy, "Level").unwrap(), "Sections")[0];
        let palette = list(sec, "Palette");
        assert_eq!(palette.len(), 18);
        let Some(Value::LongArray(words)) = get(sec, "BlockStates") else {
            panic!()
        };
        assert_eq!(words.len(), if padded { 342 } else { 320 });
        for i in 0..4096 {
            let j = conic_worldmap::decode_block_index(bytemuck::cast_slice(&words[..]), 18, i)
                .unwrap();
            let expected = match i % 19 {
                0 => 1,
                1 => 2,
                v => v,
            };
            assert_eq!(
                get(&palette[j], "Name").unwrap(),
                &nbt!(format!("custom:b{expected}"))
            );
        }
    }
    Ok(())
}

#[test]
fn single_state_and_invalid_packing() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    let modern = |states| nbt!({"DataVersion":5000,"xPos":-1,"zPos":0,"yPos":-4,"sections":[{"Y":0i8,"block_states":states}]});
    store(
        &src,
        "region",
        modern(
            nbt!({"palette":["minecraft:stone","minecraft:dirt"],"data":LongArray::new(vec![16i64;256])}),
        ),
    )?;
    edit(&src, &dst, "ReplaceBlocks=stone=dirt")?;
    assert_eq!(
        read(&dst, "region")?,
        modern(nbt!({"palette":["minecraft:dirt"]}))
    );
    let bad = temp.path().join("bad");
    let out = temp.path().join("bad-copy");
    store(
        &bad,
        "region",
        modern(nbt!({"palette":["minecraft:stone","minecraft:dirt"],"data":[L;1]})),
    )?;
    assert!(edit(&bad, &out, "ReplaceBlocks=stone=dirt").is_err());
    assert!(!out.exists());
    for field in [
        "ReplaceBlocks=bad",
        "ReplaceBlocks=foo=bad:name:here",
        "ReplaceBlocks=foo=stone;{}",
        "ReplaceBlocks=\"foo=stone,foo=dirt\"",
    ] {
        assert!(Changes::parse(field, false).is_err(), "{field}");
    }
    Ok(())
}
