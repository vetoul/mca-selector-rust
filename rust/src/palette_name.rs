//! Decode just the identifier from any of the three palette layouts.
//! Most names point directly into the decompressed chunk. Modified UTF-8
//! can require a separate string for non-BMP characters.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{borrow::Cow, fmt};

#[derive(Clone, Debug)]
pub(crate) struct Name<'a>(Cow<'a, str>);

impl<'a> Name<'a> {
    pub(crate) fn from_nbt(bytes: &'a [u8]) -> Option<Self> {
        cesu8::from_java_cesu8(bytes).ok().map(Self)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

#[derive(Deserialize)]
struct Fields<'a> {
    #[serde(borrow, rename = "Name")]
    classic: Option<Text<'a>>,
    #[serde(borrow)]
    id: Option<Text<'a>>,
    #[serde(borrow, rename = "")]
    unnamed: Option<Text<'a>>,
}

struct NameVisitor;

impl<'de> Visitor<'de> for NameVisitor {
    type Value = Name<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a palette string or compound")
    }

    fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(Name(Cow::Borrowed(value)))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Name(Cow::Owned(value.to_owned())))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let entry = Fields::deserialize(MapAccessDeserializer::new(map))?;
        // Match blocks::name even when a custom state carries multiple IDs.
        entry
            .classic
            .or(entry.id)
            .or(entry.unnamed)
            .map(|text| Name(text.0))
            .ok_or_else(|| de::Error::missing_field("Name"))
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Name<'a> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(NameVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn borrowed_names_match_full_tags_including_key_precedence() -> anyhow::Result<()> {
        #[derive(Deserialize)]
        struct List<'a> {
            #[serde(borrow)]
            entries: Vec<Name<'a>>,
        }
        for entry in [
            nbt!("minecraft:stone"),
            nbt!({"Name":"minecraft:oak_log","Properties":{"axis":"x"}}),
            nbt!({"id":"custom:雪","properties":{"n":[1,2,3]}}),
            nbt!({"":"minecraft:clay"}),
            nbt!({"":"a","id":"b","Name":"c"}),
            nbt!({"":"a","id":"b"}),
            nbt!({"Name":"custom:🧱"}),
            nbt!("custom:🧱"),
        ] {
            let data = fastnbt::to_bytes(&nbt!({"entries":[entry.clone()]}))?;
            let names: List = fastnbt::from_bytes(&data)?;
            let name = &names.entries[0];
            assert_eq!(Some(name.as_str()), crate::blocks::name(&entry));
            if !name.as_str().contains('🧱') {
                assert!(matches!(name.0, Cow::Borrowed(_)));
                assert!(data.as_ptr_range().contains(&name.as_str().as_ptr()));
            }
        }
        Ok(())
    }
}
