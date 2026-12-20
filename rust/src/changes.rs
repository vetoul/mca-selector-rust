use crate::query::{compression, duration, timestamp};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

type Tags = HashMap<String, Value>;

#[derive(Default)]
pub struct Changes {
    fields: Vec<(&'static str, Value)>,
    force: bool,
    pub(crate) timestamp: Option<u32>,
    pub(crate) codec: Option<u8>,
    biome: Option<String>,
    lighting: bool,
    entities: bool,
    blend: bool,
    retrogen: bool,
}
fn flag(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => bail!("expected true, false, 1 or 0"),
    }
}
impl Changes {
    pub fn parse(s: &str, force: bool) -> Result<Self> {
        let mut out = Self {
            force,
            ..Default::default()
        };
        for clause in s.split(',') {
            let (field, value) = clause.split_once('=').context("expected field=value")?;
            let v = value.trim().trim_matches('"');
            match field.trim().to_ascii_lowercase().as_str() {
                "inhabitedtime" => out
                    .fields
                    .push(("InhabitedTime", Value::Long(duration(v)?))),
                "lastupdate" => out.fields.push(("LastUpdate", Value::Long(duration(v)?))),
                "lightpopulated" => out
                    .fields
                    .push(("LightPopulated", Value::Byte(flag(v)? as i8))),
                "terrainpopulated" => out
                    .fields
                    .push(("TerrainPopulated", Value::Byte(flag(v)? as i8))),
                "islighton" => out.fields.push(("isLightOn", Value::Byte(flag(v)? as i8))),
                "dataversion" => out.fields.push(("DataVersion", Value::Int(v.parse()?))),
                "status" if !v.is_empty() => {
                    out.fields.push(("Status", Value::String(v.to_owned())))
                }
                "timestamp" => out.timestamp = Some(timestamp(v)?.try_into()?),
                "compression" => {
                    let codec = compression(v)? as u8;
                    ensure!(matches!(codec & 127, 1..=4), "unsupported codec {v}");
                    out.codec = Some(codec);
                }
                "biome" if !v.is_empty() => out.biome = Some(v.trim_matches('\'').to_owned()),
                "removelightinginfo" => out.lighting = flag(v)?,
                "deleteentities" => out.entities = flag(v)?,
                "forceblend" => out.blend = flag(v)?,
                "preventretrogen" => out.retrogen = flag(v)?,
                name => bail!("unsupported field or value for {name}"),
            }
        }
        Ok(out)
    }
    pub(crate) fn needs_nbt(&self, layer: &str) -> bool {
        self.codec.is_some()
            || (layer == "entities" && self.entities)
            || (layer == "region"
                && (!self.fields.is_empty()
                    || self.biome.is_some()
                    || self.lighting
                    || self.entities
                    || self.blend
                    || self.retrogen))
    }
    pub(crate) fn apply(&self, nbt: &[u8], layer: &str) -> Result<Option<Vec<u8>>> {
        if layer == "poi" || (layer == "entities" && !self.entities) {
            return Ok(None);
        }
        if self.fields.is_empty()
            && self.biome.is_none()
            && !self.lighting
            && !self.entities
            && !self.blend
            && !self.retrogen
        {
            return Ok(None);
        }
        let mut root: Value = fastnbt::from_bytes(nbt)?;
        let Value::Compound(ref mut map) = root else {
            bail!("expected a compound")
        };
        let legacy = map.contains_key("Level");
        let version = map
            .get("DataVersion")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let mut changed = false;
        if layer == "region" {
            for (name, value) in &self.fields {
                let tags = if *name == "DataVersion" {
                    &mut *map
                } else if let Some(Value::Compound(level)) = map.get_mut("Level") {
                    level
                } else {
                    &mut *map
                };
                if tags.contains_key(*name) || self.force {
                    tags.insert(name.to_string(), value.clone());
                    changed = true;
                }
            }
        }
        let body = if let Some(Value::Compound(level)) = map.get_mut("Level") {
            level
        } else {
            map
        };
        if self.entities {
            for name in ["Entities", "entities"] {
                if let Some(Value::List(items)) = body.get_mut(name)
                    && !items.is_empty()
                {
                    items.clear();
                    changed = true;
                }
            }
        }
        if layer == "region" {
            changed |= self.sections(body, legacy, version)?;
            if self.retrogen {
                ensure!(!legacy, "PreventRetrogen requires modern chunk data");
                body.remove("below_zero_retrogen");
                body.insert("Status".into(), Value::String("full".into()));
                changed = true;
            }
        }
        if !changed {
            return Ok(None);
        }
        let encoded = fastnbt::to_bytes(&root)?;
        let decoded: Value = fastnbt::from_bytes(&encoded)?;
        ensure!(decoded == root, "edited chunk failed NBT round trip");
        Ok(Some(encoded))
    }
    fn sections(&self, body: &mut Tags, legacy: bool, version: i64) -> Result<bool> {
        if !self.lighting && !self.blend && self.biome.is_none() {
            return Ok(false);
        }
        if self.lighting {
            if legacy && version < 1901 {
                body.remove("LightPopulated");
            } else {
                body.insert("isLightOn".into(), Value::Byte(0));
            }
        }
        if let Some(name) = &self.biome
            && legacy
        {
            let id = name
                .parse::<i32>()
                .context("legacy biome changes require a numeric ID")?;
            match body.get_mut("Biomes") {
                Some(Value::IntArray(ids)) => ids.fill(id),
                Some(Value::ByteArray(ids)) => ids.fill(u8::try_from(id)? as i8),
                _ => bail!("missing legacy biome array"),
            }
        }
        let mut min = -4;
        let mut max = 20;
        if let Some(Value::List(sections)) =
            body.get_mut(if legacy { "Sections" } else { "sections" })
        {
            for section in sections {
                let Value::Compound(tags) = section else {
                    bail!("invalid section")
                };
                if self.lighting {
                    tags.remove("BlockLight");
                    tags.remove("SkyLight");
                }
                if let Some(name) = &self.biome
                    && !legacy
                    && (self.force || tags.contains_key("biomes"))
                {
                    let full = if name.contains(':') {
                        name.clone()
                    } else {
                        format!("minecraft:{name}")
                    };
                    tags.insert("biomes".into(), fastnbt::nbt!({"palette":[full]}));
                }
                if let Some(y) = tags.get("Y").and_then(Value::as_i64) {
                    min = min.min(y as i32);
                    max = max.max(y as i32);
                }
            }
        }
        if self.blend {
            ensure!(!legacy, "ForceBlend requires modern chunk data");
            body.insert(
                "blending_data".into(),
                fastnbt::nbt!({"min_section":min,"max_section":max}),
            );
            body.remove("Heightmaps");
            body.remove("isLightOn");
        }
        Ok(true)
    }
}
