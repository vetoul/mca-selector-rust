use crate::blocks::{Replacements, split};
use crate::lighting::LightFlag;
use crate::query::{compression, duration, timestamp};
use crate::sections::Sections;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

#[path = "change_fields.rs"]
pub mod fields;

type Tags = HashMap<String, Value>;

pub(crate) enum Standalone {
    Native(Box<crate::script::Program>),
    Trusted {
        program: Box<crate::groovy::Groovy>,
        selected: bool,
    },
}

#[derive(Default)]
pub struct Changes {
    pub(crate) standalone: Option<Standalone>,
    scripts: HashMap<&'static str, crate::script::Program>,
    fields: Vec<(&'static str, Value)>,
    force: bool,
    pub(crate) replacements: Option<Replacements>,
    fix_status: bool,
    fix_references: bool,
    fix_heights: bool,
    pub(crate) timestamp: Option<u32>,
    pub(crate) codec: Option<u8>,
    biome: Option<String>,
    lighting: bool,
    entities: bool,
    blend: bool,
    retrogen: bool,
    clear: Option<Sections>,
    structures: Vec<String>,
}
fn flag(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => bail!("expected true, false, 1 or 0"),
    }
}
fn remove_structures(tags: &mut Tags, names: &[String]) -> bool {
    let mut changed = false;
    for key in ["structures", "Structures"] {
        if let Some(Value::Compound(metadata)) = tags.get_mut(key) {
            for field in ["References", "references", "starts", "Starts"] {
                if let Some(Value::Compound(records)) = metadata.get_mut(field) {
                    let old = records.len();
                    records.retain(|id, _| {
                        let id = id.strip_prefix("minecraft:").unwrap_or(id);
                        !names.iter().any(|s| s.eq_ignore_ascii_case(id))
                    });
                    changed |= old != records.len();
                }
            }
        }
    }
    changed
}

impl Changes {
    pub fn trusted_groovy(jar: &std::path::Path, source: &str, selected: bool) -> Result<Self> {
        Ok(Self {
            standalone: Some(Standalone::Trusted {
                program: Box::new(crate::groovy::Groovy::start(jar, source, "apply")?),
                selected,
            }),
            ..Default::default()
        })
    }

    pub fn parse(s: &str, force: bool) -> Result<Self> {
        let mut out = Self {
            force,
            ..Default::default()
        };
        if let Some(text) = s.trim_start().strip_prefix("Script:") {
            out.standalone = Some(Standalone::Native(Box::new(
                crate::script::Program::standalone(text, crate::script::Purpose::Change)?,
            )));
            return Ok(out);
        }
        for clause in split(s, ',')? {
            let (field, v) = fields::assignment(clause)?;
            match field.to_ascii_lowercase().as_str() {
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
                "deletesections" if !v.trim().is_empty() => {
                    out.clear = Some(Sections::parse(v, 0)?)
                }
                "deletestructurereference" => {
                    for name in v.split(',') {
                        let name = name.trim().trim_matches('\'');
                        ensure!(!name.is_empty(), "missing structure name");
                        out.structures
                            .push(name.strip_prefix("minecraft:").unwrap_or(name).to_owned());
                    }
                }
                name @ ("custom" | "customentities" | "custompoi") => {
                    let layer = match name {
                        "customentities" => "entities",
                        "custompoi" => "poi",
                        _ => "region",
                    };
                    let program = crate::script::Program::compile(&v.replace("\\\"", "\""))?;
                    ensure!(
                        out.scripts.insert(layer, program).is_none(),
                        "only one script per layer"
                    );
                }
                "replaceblocks" => {
                    ensure!(out.replacements.is_none(), "specify ReplaceBlocks once");
                    out.replacements = Some(Replacements::parse(&v.replace("\\\"", "\""))?);
                }
                "fixheightmaps" => out.fix_heights = flag(v)?,
                "fixstructurereferences" => out.fix_references = flag(v)?,
                "fixstatus" => out.fix_status = flag(v)?,
                "forceblend" => out.blend = flag(v)?,
                "preventretrogen" => out.retrogen = flag(v)?,
                name => bail!("unsupported field or value for {name}"),
            }
        }
        Ok(out)
    }
    pub(crate) fn applies_to(&self, layer: &str) -> bool {
        self.needs_nbt(layer) || self.timestamp.is_some()
    }
    pub(crate) fn needs_nbt(&self, layer: &str) -> bool {
        self.scripts.contains_key(layer)
            || self.codec.is_some()
            || (layer != "entities" && self.replacements.is_some())
            || (layer == "region" && (self.fix_status || self.fix_heights || self.fix_references))
            || self.clear.is_some()
            || (layer == "entities" && self.entities)
            || (layer == "region"
                && (!self.fields.is_empty()
                    || !self.structures.is_empty()
                    || self.biome.is_some()
                    || self.lighting
                    || self.entities
                    || self.blend
                    || self.retrogen))
    }
    pub(crate) fn apply(
        &self,
        nbt: &[u8],
        layer: &str,
        chunk: (i32, i32),
        terrain: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>> {
        let script = self.scripts.get(layer);
        if script.is_none()
            && self.clear.is_none()
            && ((layer == "poi" && terrain.is_none()) || (layer == "entities" && !self.entities))
        {
            return Ok(None);
        }
        if script.is_none()
            && !self.fix_status
            && !self.fix_references
            && !self.fix_heights
            && self.replacements.is_none()
            && self.fields.is_empty()
            && self.clear.is_none()
            && self.structures.is_empty()
            && self.biome.is_none()
            && !self.lighting
            && !self.entities
            && !self.blend
            && !self.retrogen
        {
            return Ok(None);
        }
        let mut root: Value = fastnbt::from_bytes(nbt)?;
        let span = if layer == "region" && (self.fix_heights || self.replacements.is_some()) {
            Some(crate::heights::Span::read(&root)?)
        } else {
            None
        };
        let mut changed = match &self.clear {
            Some(sections) => sections.clear(&mut root, layer)?,
            None => false,
        };
        if let Some(program) = script {
            let (value, edited) = program.change(layer, root, chunk)?;
            root = value;
            changed |= edited;
        }
        let Value::Compound(ref mut map) = root else {
            bail!("expected a compound")
        };
        let legacy = map.contains_key("Level");
        let version = map
            .get("DataVersion")
            .or_else(|| {
                map.get("Level")
                    .and_then(|level| crate::query::get(level, "DataVersion"))
            })
            .and_then(Value::as_i64)
            .unwrap_or_default();
        if layer == "region" {
            for &(name, ref value) in &self.fields {
                let name = if name == "LightPopulated" {
                    let Some(key) = LightFlag::for_version(version).name() else {
                        continue;
                    };
                    key
                } else {
                    name
                };
                let tags = if name == "DataVersion" {
                    &mut *map
                } else if let Some(Value::Compound(level)) = map.get_mut("Level") {
                    level
                } else {
                    &mut *map
                };
                if tags.contains_key(name) || self.force {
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
        if layer == "poi"
            && let (Some(replacements), Some(terrain)) = (&self.replacements, terrain)
        {
            changed |= replacements.poi(body, terrain, chunk)?;
        }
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
            if self.fix_status
                && matches!(body.get(if legacy{"Sections"}else{"sections"}),Some(Value::List(list)) if !list.is_empty())
                && let Some(Value::String(status)) = body.get_mut("Status")
                && matches!(status.as_str(), "empty" | "minecraft:empty")
            {
                *status = if status.starts_with("minecraft:") {
                    "minecraft:full"
                } else {
                    "full"
                }
                .into();
                changed = true;
            }
            let replaced = match &self.replacements {
                Some(rules) => rules.replace(body, version, chunk, legacy)?,
                None => false,
            };
            changed |= replaced;
            if self.fix_heights || replaced {
                changed |= crate::heights::repair(
                    body,
                    span.context("missing terrain dimensions")?,
                    self.fix_heights,
                )?;
            }
            changed |= self.sections(body, legacy, version)?;
            if !self.structures.is_empty() {
                changed |= remove_structures(body, &self.structures);
            }
            if self.fix_references {
                changed |= crate::structures::repair_references(body);
            }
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
            match LightFlag::for_version(version) {
                LightFlag::Populated => {
                    body.remove("LightPopulated");
                }
                LightFlag::Absent => {}
                LightFlag::On => {
                    body.insert("isLightOn".into(), Value::Byte(0));
                }
            }
        }
        // Early 1.18 snapshots kept Level.Sections while already storing
        // biome palettes inside each section. Look at both layouts.
        let key = if legacy { "Sections" } else { "sections" };
        let numeric = legacy && (version < 2832 || body.contains_key("Biomes"));
        if let Some(name) = &self.biome
            && numeric
        {
            ensure!(
                !matches!(body.get(key),Some(Value::List(list)) if list.iter().any(|s|crate::query::get(s,"biomes").is_some())),
                "Ambiguous biome layout"
            );
            let id = crate::legacy::biome_id(name).context("unknown numeric biome ID")?;
            match body.get_mut("Biomes") {
                Some(Value::IntArray(ids)) => ids.fill(id),
                Some(Value::ByteArray(ids)) => ids.fill(u8::try_from(id)? as i8),
                _ => bail!("missing legacy biome array"),
            }
        }
        let palette_biome = self
            .biome
            .as_deref()
            .filter(|_| !numeric)
            .map(|input| {
                let name = crate::legacy::palette_biome(input, version).with_context(|| {
                    format!("No biome name for ID {input} at DataVersion {version}")
                })?;
                Ok::<_, anyhow::Error>(if name.contains(':') {
                    name.to_owned()
                } else {
                    format!("minecraft:{name}")
                })
            })
            .transpose()?;
        let mut min = -4;
        let mut max = 20;
        if let Some(Value::List(sections)) = body.get_mut(key) {
            for section in sections {
                let Value::Compound(tags) = section else {
                    bail!("invalid section")
                };
                if self.lighting {
                    tags.remove("BlockLight");
                    tags.remove("SkyLight");
                }
                if let Some(name) = &palette_biome
                    && (self.force || tags.contains_key("biomes"))
                {
                    tags.insert("biomes".into(), fastnbt::nbt!({"palette":[name.clone()]}));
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
