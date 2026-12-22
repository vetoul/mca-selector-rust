//! Read-only terrain metadata shown by the field editor for a single chunk.
//! Never retain the decoded NBT tree or open its companion files for a preview.
use crate::{lighting::LightFlag, query::get, region::Reader, selection::Selection, world::World};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;

pub const CODECS: &[&str] = &[
    "ZLIB",
    "GZIP",
    "LZ4",
    "UNCOMPRESSED",
    "ZLIB_EXT",
    "GZIP_EXT",
    "LZ4_EXT",
    "UNCOMPRESSED_EXT",
];

pub struct Current {
    pub chunk: (i32, i32),
    values: Vec<(&'static str, String)>,
}

impl Current {
    pub fn read(world: &World, selection: &Selection) -> Result<Self> {
        let (r, i) = world.single_chunk(selection)?;
        let mut reader = Reader::open_slot(&world.layers.region, r, i)?;
        ensure!(
            reader.mask.contains(i),
            "Chunk no longer available. Reload the world."
        );
        let mut scratch = Vec::new();
        let mut buffer = Vec::new();
        let (codec, nbt) = reader.decode_view(i, &mut buffer, &mut scratch)?;
        let root: Value = fastnbt::from_bytes(nbt)?;
        Self::from_tags(r.chunk(i), &root, reader.slots[i].epoch_seconds(), codec)
    }

    fn from_tags(chunk: (i32, i32), root: &Value, stamp: i32, codec: u8) -> Result<Self> {
        let body = get(root, "Level").unwrap_or(root);
        ensure!(matches!(body, Value::Compound(_)), "Invalid chunk root");
        let method = CODECS
            .iter()
            .find(|name| crate::query::compression(name).is_ok_and(|c| c as u8 == codec))
            .context("Unsupported chunk compression")?;
        let mut values = vec![
            ("Timestamp", stamp.to_string()),
            ("Compression", (*method).to_owned()),
        ];
        let version = get(root, "DataVersion")
            .or_else(|| get(body, "DataVersion"))
            .and_then(Value::as_i64);
        if let Some(v) = version {
            values.push(("DataVersion", v.to_string()));
        }
        if crate::chunk_status::supported(version.unwrap_or_default(), get(root, "Level").is_some())
            && let Some(s) = get(body, crate::chunk_status::key(version.unwrap_or_default()))
                .and_then(Value::as_str)
        {
            values.push(("Status", s.into()));
        }
        for key in [
            "InhabitedTime",
            "LastUpdate",
            "TerrainPopulated",
            "isLightOn",
        ] {
            if let Some(v) = get(body, key).and_then(Value::as_i64) {
                values.push((key, v.to_string()));
            }
        }
        if let Some(flag) = LightFlag::for_version(version.unwrap_or(100)).name()
            && let Some(v) = get(body, flag).and_then(Value::as_i64)
        {
            values.push(("LightPopulated", v.to_string()));
        }
        Ok(Self { chunk, values })
    }

    pub fn supports(name: &str) -> bool {
        matches!(
            name,
            "Timestamp"
                | "Compression"
                | "DataVersion"
                | "Status"
                | "InhabitedTime"
                | "LastUpdate"
                | "TerrainPopulated"
                | "isLightOn"
                | "LightPopulated"
        )
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find_map(|(key, value)| (*key == name).then_some(value.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn nested_level_metadata_keeps_missing_flags_distinct_from_zero() -> Result<()> {
        let old = nbt!({"DataVersion":1343,"Level":{"InhabitedTime":0i64,"TerrainPopulated":1i8,"LightPopulated":0i8}});
        let current = Current::from_tags((-3, 4), &old, 12345, 130)?;
        assert_eq!(current.value("InhabitedTime"), Some("0"));
        assert_eq!(current.value("LastUpdate"), None);
        assert_eq!(current.value("LightPopulated"), Some("0"));
        assert_eq!(current.value("TerrainPopulated"), Some("1"));
        assert_eq!(current.value("Compression"), Some("ZLIB_EXT"));
        assert_eq!(current.value("Timestamp"), Some("12345"));
        let middle = nbt!({"DataVersion":1800,"Level":{"LightPopulated":1i8,"isLightOn":1i8}});
        assert_eq!(
            Current::from_tags((0, 0), &middle, 1, 4)?.value("LightPopulated"),
            None
        );
        let new = nbt!({"DataVersion":3465,"isLightOn":1i8,"LightPopulated":0i8});
        assert_eq!(
            Current::from_tags((0, 0), &new, 1, 4)?.value("LightPopulated"),
            Some("1")
        );
        Ok(())
    }
}
