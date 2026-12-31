//! Fields used by the metadata phase of a query. Use the same bounded NBT
//! walk as counter edits so unrequested sections can be skipped as a unit.
use super::Walk;
use crate::lighting::LightFlag;
use anyhow::{Result, ensure};
use fastnbt::Tag;
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::borrow::Cow;

// The data version can appear after either spelling, or outside Level.
// Only check the type after resolving which field belongs to the game.
#[derive(Debug, PartialEq)]
enum StatusTag {
    Name(Cow<'static, str>),
    Other,
}

// The checked Serde fallback can encounter modded lists under the unused
// key. Consume them in place without buffering a value tree.
impl<'de> Deserialize<'de> for StatusTag {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ReadTag;
        impl<'de> Visitor<'de> for ReadTag {
            type Value = StatusTag;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a generation status")
            }
            fn visit_str<E>(self, text: &str) -> Result<Self::Value, E> {
                Ok(StatusTag::Name(Cow::Owned(text.to_owned())))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(StatusTag::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(StatusTag::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                IgnoredAny.visit_map(map)?;
                Ok(StatusTag::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                IgnoredAny.visit_seq(seq)?;
                Ok(StatusTag::Other)
            }
        }
        d.deserialize_any(ReadTag)
    }
}

// The version used to pick a chunk layout may be a different numeric
// width. The DataVersion and coordinate predicates require actual TAG_Int
// values, even when fastnbt falls back to the general Serde decoder.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Integer {
    #[default]
    Missing,
    Int(i32),
    OtherNumber(i32),
    Other,
}

impl Integer {
    fn exact(self) -> Option<i32> {
        match self {
            Self::Int(n) => Some(n),
            _ => None,
        }
    }

    fn numeric(self) -> Option<i32> {
        match self {
            Self::Int(n) | Self::OtherNumber(n) => Some(n),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Integer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ReadInt;
        impl<'de> Visitor<'de> for ReadInt {
            type Value = Integer;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an NBT integer tag")
            }
            fn visit_i32<E>(self, n: i32) -> Result<Integer, E> {
                Ok(Integer::Int(n))
            }
            fn visit_i64<E>(self, n: i64) -> Result<Integer, E> {
                Ok(Integer::OtherNumber(n as i32))
            }
            fn visit_f64<E>(self, n: f64) -> Result<Integer, E> {
                Ok(Integer::OtherNumber(n as i32))
            }
            fn visit_str<E>(self, _: &str) -> Result<Integer, E> {
                Ok(Integer::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Integer, A::Error> {
                IgnoredAny.visit_map(map)?;
                Ok(Integer::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Integer, A::Error> {
                IgnoredAny.visit_seq(seq)?;
                Ok(Integer::Other)
            }
        }
        d.deserialize_any(ReadInt)
    }
}

#[derive(Default, Deserialize, Debug, PartialEq)]
#[serde(default)]
#[allow(non_snake_case)]
pub(crate) struct Fields {
    DataVersion: Integer,
    pub InhabitedTime: i64,
    pub LastUpdate: i64,
    pub LightPopulated: i8,
    pub isLightOn: i8,
    xPos: Integer,
    yPos: Integer,
    zPos: Integer,
    Status: Option<StatusTag>,
    #[serde(rename = "status")]
    modern_status: Option<StatusTag>,
    pub Level: Option<Box<Fields>>,
    #[serde(skip)]
    fallback: bool,
}

impl Fields {
    fn version_tag(&self) -> Integer {
        // 15w32a stored DataVersion inside Level. A present root tag
        // takes precedence, even if the tag is not an integer.
        match (&self.Level, self.DataVersion) {
            (Some(level), Integer::Missing) => level.DataVersion,
            (_, version) => version,
        }
    }

    pub(crate) fn data_version(&self) -> Option<i32> {
        self.version_tag().exact()
    }

    pub(crate) fn layout_version(&self) -> i32 {
        self.version_tag().numeric().unwrap_or(100)
    }

    // Only the name-based projection proves both time fields and the
    // root version have the overlay's wire types. Serde also accepts
    // positional structs, whose field order differs from Times.
    pub(crate) fn overlay_version(&self) -> Option<i32> {
        (!self.fallback).then(|| self.DataVersion.exact().unwrap_or_default())
    }

    pub(crate) fn inhabited_time(&self) -> i64 {
        self.Level.as_deref().unwrap_or(self).InhabitedTime
    }

    pub(crate) fn light(&self) -> i8 {
        let body = self.Level.as_deref().unwrap_or(self);
        match LightFlag::for_version(self.layout_version().into()) {
            LightFlag::Populated => body.LightPopulated,
            LightFlag::Absent => 0,
            LightFlag::On => body.isLightOn,
        }
    }

    pub(crate) fn coordinate(&self, name: &str) -> Option<i32> {
        let body = match self.layout_version() {
            ..100 => return None,
            100..2844 if name == "ypos" => return None,
            100..2844 => self.Level.as_deref()?,
            _ => self,
        };
        match name {
            "xpos" => body.xPos,
            "ypos" => body.yPos,
            "zpos" => body.zPos,
            _ => unreachable!(),
        }
        .exact()
    }

    fn generation_tag(&self) -> Option<&StatusTag> {
        let body = self.Level.as_deref().unwrap_or(self);
        let version = self.version_tag().numeric().unwrap_or_default();
        if !crate::chunk_status::supported(version.into(), self.Level.is_some()) {
            return None;
        }
        if i64::from(version) >= crate::chunk_status::NOISE_BIOMES {
            body.modern_status.as_ref()
        } else {
            body.Status.as_ref()
        }
    }

    pub(crate) fn status(&self) -> Option<&str> {
        match self.generation_tag()? {
            StatusTag::Name(name) => Some(name),
            StatusTag::Other => None,
        }
    }

    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        let mut fields = Self::default();
        fields.read_into(bytes)?;
        Ok(fields)
    }

    /// Populate the scan's existing record. Only use the result on success.
    pub(crate) fn read_into(&mut self, bytes: &[u8]) -> Result<()> {
        let (mut input, _) = Walk::new(bytes)?;
        if !self.project(&mut input, true)? {
            // Preserve checked conversions and duplicate field handling.
            *self = Self {
                fallback: true,
                ..fastnbt::from_bytes(bytes)?
            };
        }
        ensure!(
            !matches!(self.generation_tag(), Some(StatusTag::Other)),
            "Expected a string for the generation status"
        );
        Ok(())
    }

    fn project(&mut self, input: &mut Walk<'_>, root: bool) -> Result<bool> {
        // Reuse only the allocation, never a tag from the previous chunk.
        // A flat chunk must not inherit a Level wrapper from an older one.
        let mut spare = self.Level.take();
        *self = Self::default();
        let mut seen = 0_u16;
        loop {
            let tag = input.tag()?;
            if tag == Tag::End {
                return Ok(true);
            }
            let name = input.string()?;
            // Each field has a unique bit. Do not consume a value until
            // we know the tag width and that it is the first occurrence.
            macro_rules! field {
                ($bit:literal, $field:ident, $kind:ident, $value:expr) => {{
                    if tag != Tag::$kind || seen & (1 << $bit) != 0 {
                        return Ok(false);
                    }
                    seen |= 1 << $bit;
                    self.$field = $value;
                }};
            }
            match name {
                b"DataVersion" => {
                    field!(
                        0,
                        DataVersion,
                        Int,
                        Integer::Int(i32::from_be_bytes(input.take()?))
                    )
                }
                // Modded saves sometimes store a 32-bit tick count. Widen
                // directly so unrelated arrays can still be skipped in place.
                b"InhabitedTime" if tag == Tag::Int => {
                    field!(
                        1,
                        InhabitedTime,
                        Int,
                        i64::from(i32::from_be_bytes(input.take()?))
                    )
                }
                b"InhabitedTime" => {
                    field!(1, InhabitedTime, Long, i64::from_be_bytes(input.take()?))
                }
                b"LastUpdate" if tag == Tag::Int => {
                    field!(
                        2,
                        LastUpdate,
                        Int,
                        i64::from(i32::from_be_bytes(input.take()?))
                    )
                }
                b"LastUpdate" => field!(2, LastUpdate, Long, i64::from_be_bytes(input.take()?)),
                // MCA Selector 2.9 writes a TAG_Long when editing legacy
                // flags. Only accept its two exact encodings here.
                b"LightPopulated" if tag == Tag::Long => {
                    field!(3, LightPopulated, Long, {
                        match i64::from_be_bytes(input.take()?) {
                            0 => 0,
                            1 => 1,
                            _ => return Ok(false),
                        }
                    })
                }
                b"LightPopulated" => {
                    field!(3, LightPopulated, Byte, i8::from_be_bytes(input.take()?))
                }
                b"isLightOn" => field!(4, isLightOn, Byte, i8::from_be_bytes(input.take()?)),
                b"xPos" => field!(
                    5,
                    xPos,
                    Int,
                    Integer::Int(i32::from_be_bytes(input.take()?))
                ),
                b"yPos" => field!(
                    6,
                    yPos,
                    Int,
                    Integer::Int(i32::from_be_bytes(input.take()?))
                ),
                b"zPos" => field!(
                    7,
                    zPos,
                    Int,
                    Integer::Int(i32::from_be_bytes(input.take()?))
                ),
                b"Status" | b"status" => {
                    let field = if name == b"Status" {
                        &mut self.Status
                    } else {
                        &mut self.modern_status
                    };
                    if field.is_some() {
                        return Ok(false);
                    }
                    *field = Some(if tag == Tag::String {
                        StatusTag::Name(read_status(input)?)
                    } else {
                        input.skip_value(tag)?;
                        StatusTag::Other
                    });
                }
                b"Sections" | b"sections" if tag == Tag::List => {
                    super::section_skip::skip_sections(input)?
                }
                b"Level" if root => field!(8, Level, Compound, {
                    let mut level = spare.take().unwrap_or_default();
                    if !level.project(input, false)? {
                        return Ok(false);
                    }
                    Some(level)
                }),
                b"Level" => return Ok(false),
                // Serde checks the encoding of field names and rejects
                // special array tokens. Delegate unfamiliar keys to it.
                _ if name.starts_with(b"__") || !name.is_ascii() => return Ok(false),
                _ => input.skip_value(tag)?,
            }
        }
    }
}

fn read_status(input: &mut Walk<'_>) -> Result<Cow<'static, str>> {
    Ok(match input.string()? {
        b"minecraft:full" => Cow::Borrowed("minecraft:full"),
        b"full" => Cow::Borrowed("full"),
        b"minecraft:noise_biomes" => Cow::Borrowed("minecraft:noise_biomes"),
        raw => Cow::Owned(cesu8::from_java_cesu8(raw)?.into_owned()),
    })
}

#[cfg(test)]
#[path = "metadata_section_tests.rs"]
mod section_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{ByteArray, IntArray, LongArray, nbt};

    #[test]
    fn projection_matches_serde_in_flat_and_nested_chunks() -> Result<()> {
        let ignored = nbt!({
            "num":[1i32,2i32], "empty":[], "InhabitedTime":-7i64,
            "nested":[[{"Level":{"Status":"full","LastUpdate":333i64}}]],
            "text":["foo","bar"], "precise":[1.5f64, -4.5f64],
            "raw":ByteArray::new(vec![0;256]),
            "heights":IntArray::new(vec![-7;256]),
            "states":LongArray::new(vec![i64::MIN;320])
        });
        for status in ["full", "minecraft:full", "mod:résumé", "mod:🌍"] {
            let flat = nbt!({"DataVersion":3465,"InhabitedTime": i64::MAX,
                "LastUpdate":-50i64,"Status":status,"sections":[ignored.clone()],
                "xPos":-129,"zPos":i32::MAX,"yPos":-4,"LightPopulated":-1i8,"isLightOn":1i8});
            let legacy = nbt!({"DataVersion":1343, "Level":flat.clone(),
                "InhabitedTime":90i64, "Status":"empty"});
            for input in [flat, legacy, nbt!({"sections":[ignored.clone()]})] {
                let data = fastnbt::to_bytes(&input)?;
                let (mut walk, _) = Walk::new(&data)?;
                let mut fields = Fields::default();
                assert!(fields.project(&mut walk, true)?);
                assert_eq!(fields, fastnbt::from_bytes::<Fields>(&data)?);
                assert!(walk.path.capacity() == 0 && walk.bytes.is_empty());
                assert_eq!(Fields::read(&data)?, fields);
            }
        }
        Ok(())
    }

    #[test]
    fn reused_metadata_never_inherits_a_previous_chunks_tags() -> Result<()> {
        let mut fields = Fields::default();
        let wrapped = fastnbt::to_bytes(&nbt!({
            "DataVersion": 2730,
            "Level": {"xPos":8, "zPos":-3, "Status":"mod:ready", "InhabitedTime":70i64,
                      "LastUpdate":51i64, "isLightOn":1i8}
        }))?;
        fields.read_into(&wrapped)?;
        let allocation = std::ptr::from_ref(fields.Level.as_deref().unwrap());
        let sparse = fastnbt::to_bytes(&nbt!({"Level":{"DataVersion":2730, "xPos":9}}))?;
        fields.read_into(&sparse)?;
        assert_eq!(
            allocation,
            std::ptr::from_ref(fields.Level.as_deref().unwrap())
        );
        assert_eq!(fields, fastnbt::from_bytes::<Fields>(&sparse)?);
        assert_eq!(fields.coordinate("xpos"), Some(9));
        assert_eq!(fields.coordinate("zpos"), None);

        let mut damaged = wrapped.clone();
        damaged.pop();
        assert!(fields.read_into(&damaged).is_err());
        for tag in [
            nbt!({"DataVersion":3465, "Status":"full", "yPos":-4, "xPos":23}),
            nbt!({"Level":{"DataVersion":2730, "LastUpdate":8i16}}),
            nbt!({"DataVersion":5116, "status":"minecraft:noise_biomes"}),
            nbt!({"Level":{}}),
            nbt!({}),
        ] {
            let bytes = fastnbt::to_bytes(&tag)?;
            fields.read_into(&bytes)?;
            assert_eq!(fields, Fields::read(&bytes)?);
            assert_eq!(
                fields,
                Fields {
                    fallback: fields.fallback,
                    ..fastnbt::from_bytes(&bytes)?
                }
            );
        }
        assert_eq!(fields, Fields::default());
        Ok(())
    }

    #[test]
    fn nonstandard_fields_use_serde_semantics() -> Result<()> {
        for input in [
            nbt!({"LastUpdate":1i16,"Status":"full"}),
            nbt!({"Level":{"LightPopulated":-1i64}}),
            nbt!({"LightPopulated":257i64}),
            nbt!({"xPos":2i16,"InhabitedTime":300i32}),
            nbt!({"InhabitedTime":"123"}),
            nbt!({"Level":{"Level":{"DataVersion":9}}}),
            nbt!({"Level":"unexpected"}),
            nbt!({"mod:世界":6i8}),
            nbt!({"__custom":-1i32}),
        ] {
            let data = fastnbt::to_bytes(&input)?;
            let (mut walk, _) = Walk::new(&data)?;
            assert!(!Fields::default().project(&mut walk, true)?);
            let actual = Fields::read(&data);
            let expected = fastnbt::from_bytes::<Fields>(&data);
            assert_eq!(actual.is_ok(), expected.is_ok());
            assert_eq!(
                actual.ok(),
                expected.ok().map(|fields| Fields {
                    fallback: true,
                    ..fields
                })
            );
        }
        for key in [b"__fastnbt_byte_array".as_slice(), &[0xff]] {
            let mut raw = vec![10, 0, 0, 1, 0, key.len() as u8];
            raw.extend_from_slice(key);
            raw.extend([1, 0]);
            assert!(fastnbt::from_bytes::<Fields>(&raw).is_err());
            assert!(Fields::read(&raw).is_err());
        }
        let mut dup = fastnbt::to_bytes(&nbt!({"InhabitedTime":77i64}))?;
        let again = dup[3..].to_vec();
        dup.pop();
        dup.extend(again);
        assert!(Fields::read(&dup).is_err());
        Ok(())
    }

    #[test]
    fn legacy_light_edits_keep_the_checked_projection() -> Result<()> {
        for flag in [0_i64, 1] {
            let data =
                fastnbt::to_bytes(&nbt!({"DataVersion":1139,"Level":{"LightPopulated":flag}}))?;
            let fields = Fields::read(&data)?;
            assert_eq!(fields, fastnbt::from_bytes::<Fields>(&data)?);
            assert_eq!(i64::from(fields.light()), flag);
            assert_eq!(fields.overlay_version(), Some(1139));
        }
        let mut duplicate = fastnbt::to_bytes(&nbt!({"LightPopulated":1i8}))?;
        duplicate.pop();
        duplicate.extend_from_slice(&fastnbt::to_bytes(&nbt!({"LightPopulated":0i64}))?[3..]);
        assert!(Fields::read(&duplicate).is_err());
        Ok(())
    }

    #[test]
    fn int_tick_counts_are_widened_without_reparsing_the_chunk() -> Result<()> {
        for tick in [i32::MIN, -1, 0, i32::MAX] {
            let data =
                fastnbt::to_bytes(&nbt!({"Level":{"LastUpdate":tick,"InhabitedTime":tick}}))?;
            let (mut walk, _) = Walk::new(&data)?;
            let mut fields = Fields::default();
            assert!(fields.project(&mut walk, true)?);
            assert_eq!(fields, fastnbt::from_bytes::<Fields>(&data)?);
            let body = fields.Level.unwrap();
            assert_eq!(
                (body.LastUpdate, body.InhabitedTime),
                (i64::from(tick), i64::from(tick))
            );
        }
        Ok(())
    }

    #[test]
    fn only_the_active_generation_tag_has_to_be_a_string() -> Result<()> {
        for version in [1343, 2230, 3465, 5115, 5116, 5141] {
            let (active, inactive) = if version >= 5116 {
                ("status", "Status")
            } else {
                ("Status", "status")
            };
            for other in [
                nbt!(17i32),
                nbt!(1.25f32),
                nbt!(vec![0i8; 2]),
                nbt!({"mod":[1, 2]}),
                nbt!(ByteArray::new(vec![0; 8192])),
            ] {
                for fallback in [false, true] {
                    // A short forces the checked Serde conversion.
                    let ticks = if fallback { nbt!(42i16) } else { nbt!(42i32) };
                    let body = nbt!({active:"full", inactive:other.clone(), "LastUpdate":ticks});
                    let chunk = if version < 2844 {
                        nbt!({"Level":body, "DataVersion":version})
                    } else {
                        let fastnbt::Value::Compound(mut tags) = body else {
                            unreachable!()
                        };
                        tags.insert("DataVersion".into(), nbt!(version));
                        fastnbt::Value::Compound(tags)
                    };
                    let fields = Fields::read(&fastnbt::to_bytes(&chunk)?)?;
                    assert_eq!(fields.status(), (version >= 1466).then_some("full"));
                    assert_eq!(fields.Level.as_deref().unwrap_or(&fields).LastUpdate, 42);
                }
            }
        }
        for bad in [
            nbt!({"Status":42i64}),
            nbt!({"DataVersion":2230,"Level":{"Status":{},"status":"full"}}),
            nbt!({"DataVersion":5115,"Status":42i64,"status":"full"}),
            nbt!({"DataVersion":5116,"status":42i64,"Status":"full"}),
            nbt!({"DataVersion":5141,"status":[],"LastUpdate":42i16}),
        ] {
            assert!(Fields::read(&fastnbt::to_bytes(&bad)?).is_err(), "{bad:?}");
        }
        Ok(())
    }

    #[test]
    fn truncated_or_too_deep_unrequested_sections_are_rejected() -> Result<()> {
        let data = fastnbt::to_bytes(&nbt!({
            "Level":{"Sections":[{"Y":1i8,"data":LongArray::new(vec![1,2,3])}],
            "InhabitedTime":420i64}
        }))?;
        for end in 0..data.len() {
            assert!(Fields::read(&data[..end]).is_err(), "byte {end}");
        }
        let mut deep = vec![10, 0, 0];
        for _ in 0..260 {
            deep.extend_from_slice(&[10, 0, 1, b'x']);
        }
        deep.extend_from_slice(&[0; 261]);
        assert!(Fields::read(&deep).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the MCWorldLib copy at MCA_SELECTOR_ENTITY_FIXTURE"]
    fn measure_metadata_projection() -> Result<()> {
        use crate::{region::Reader, world::World};
        use std::{hint::black_box, time::Instant};

        let path = std::env::var_os("MCA_SELECTOR_ENTITY_FIXTURE").unwrap();
        let world = World::open(path.as_ref())?;
        assert_eq!(world.count, 1967);
        let mut chunks = Vec::new();
        let (mut buf, mut nbt) = (Vec::new(), Vec::new());
        for (&pos, mask) in &world.regions {
            let mut file = Reader::open(&world.layers.region, pos)?;
            for slot in mask.indices() {
                file.decode(slot, &mut buf, &mut nbt)?;
                let (mut walk, _) = Walk::new(&nbt)?;
                let mut fields = Fields::default();
                assert!(fields.project(&mut walk, true)?);
                assert_eq!(fields, fastnbt::from_bytes::<Fields>(&nbt)?);
                chunks.push(nbt.clone());
            }
        }
        assert_eq!(chunks.len(), 1967);
        let mut times = [vec![], vec![]];
        for round in 0..=20 {
            for k in [round % 2, 1 - round % 2] {
                let start = Instant::now();
                for bytes in black_box(&chunks) {
                    black_box(if k == 0 {
                        fastnbt::from_bytes::<Fields>(bytes)?
                    } else {
                        Fields::read(bytes)?
                    });
                }
                if round > 0 {
                    times[k].push(start.elapsed());
                }
            }
        }
        for (label, samples) in ["Serde", "Projection"].into_iter().zip(&mut times) {
            samples.sort_unstable();
            let median = (samples[9] + samples[10]) / 2;
            println!("{label} median {median:?} for {} chunks", chunks.len());
        }
        Ok(())
    }
}
