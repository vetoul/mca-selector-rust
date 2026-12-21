use crate::blocks::{Affected, Replacements, split};
use crate::lighting::LightFlag;
use crate::nbt_wire::{CounterEdit, edit_counters};
use crate::query::{compression, duration, timestamp};
use crate::sections::Sections;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

#[path = "biome_edit.rs"]
mod biome_edit;

#[path = "blending.rs"]
mod blending;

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
    pub fn trusted_groovy(
        jar: &std::path::Path,
        source: &str,
        selected: bool,
        layers: &crate::world::Layers,
    ) -> Result<Self> {
        Ok(Self {
            standalone: Some(Standalone::Trusted {
                program: Box::new(crate::groovy::Groovy::start(jar, source, "apply", layers)?),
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
                    // Apply one grid conversion for the final requested status.
                    out.fields.retain(|(name, _)| *name != "Status");
                    out.fields.push(("Status", Value::String(v.to_owned())))
                }
                "timestamp" => out.timestamp = Some(timestamp(v)? as u32),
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
        // An entirely redundant replacement list requires no chunk decoding.
        // Keep identity rules in mixed lists for legacy overlap checks.
        if out
            .replacements
            .as_ref()
            .is_some_and(Replacements::is_identity)
        {
            out.replacements = None;
        }
        ensure!(
            !out.blend || !out.fields.iter().any(|(field, _)| *field == "DataVersion"),
            "ForceBlend can change DataVersion. Apply these fields separately."
        );
        Ok(out)
    }
    pub fn forces_blending(&self) -> bool {
        self.blend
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
    /// Block edits share one mask between the region and POI layer for
    /// the same slot. Other field changes need no cross-layer state.
    pub(crate) fn apply(
        &self,
        nbt: &[u8],
        layer: &str,
        chunk: (i32, i32),
        sites: Option<&mut Affected>,
    ) -> Result<Option<Vec<u8>>> {
        let script = self.scripts.get(layer);
        if script.is_none()
            && self.clear.is_none()
            && ((layer == "poi" && sites.is_none()) || (layer == "entities" && !self.entities))
        {
            return Ok(None);
        }
        if script.is_none()
            && !self.fix_status
            && !self.fix_references
            && !self.fix_heights
            && self.replacements.is_none()
            && self.clear.is_none()
            && self.structures.is_empty()
            && self.biome.is_none()
            && !self.lighting
            && !self.entities
            && !self.blend
            && !self.retrogen
        {
            if self.fields.is_empty() {
                return Ok(None);
            }
            if layer == "region" {
                match edit_counters(nbt, &self.fields, self.force)? {
                    CounterEdit::Unchanged => return Ok(None),
                    CounterEdit::Patched(bytes) => return Ok(Some(bytes)),
                    CounterEdit::Rebuild => {}
                }
            }
        }
        let mut root: Value = fastnbt::from_bytes(nbt)?;
        let span = if layer == "region" && (self.fix_heights || self.replacements.is_some()) {
            Some(crate::heights::Span::read(&root)?)
        } else {
            None
        };
        let mut records = crate::nbt_wire::Records::default();
        let mut changed = match &self.clear {
            Some(sections) => sections.clear(&mut root, layer, &mut records)?,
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
                } else if name == "Status" {
                    crate::chunk_status::key(version)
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
                let current = tags.get(name);
                if (current.is_some() || self.force) && current != Some(value) {
                    if name == "status" {
                        crate::chunk_status::transition(
                            tags,
                            version,
                            value.as_str(),
                            self.retrogen,
                        )?;
                    }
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
            && let Some(affected) = sites.as_deref().filter(|mask| !mask.is_empty())
        {
            changed |= affected.clean_poi(body, chunk, &mut records)?;
        }
        if self.entities {
            for name in ["Entities", "entities"] {
                if let Some(Value::List(items)) = body.get_mut(name)
                    && !items.is_empty()
                {
                    records.clear(name);
                    items.clear();
                    changed = true;
                }
            }
        }
        if layer == "region" {
            if self.fix_status
                && matches!(body.get(if legacy{"Sections"}else{"sections"}),Some(Value::List(list)) if !list.is_empty())
                && let Some(Value::String(status)) = body.get_mut(crate::chunk_status::key(version))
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
                Some(rules) => {
                    rules.prepare_air(
                        body,
                        version,
                        span.context("missing terrain dimensions")?,
                    )?;
                    rules.replace(body, version, chunk, legacy, &mut records, sites)?
                }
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
            if let Some(name) = &self.biome {
                changed |= biome_edit::apply(body, legacy, version, name, self.force)?;
            }
            if self.lighting {
                changed |= remove_lighting(body, legacy, version)?;
            }
            if self.blend {
                changed |= blending::apply(body, legacy)?;
            }
            if !self.structures.is_empty() {
                changed |= remove_structures(body, &self.structures);
            }
            if self.fix_references {
                changed |= crate::structures::repair_references(body);
            }
            if self.retrogen {
                ensure!(!legacy, "PreventRetrogen requires modern chunk data");
                changed |= crate::chunk_status::prevent_retrogen(body, version)?;
            }
        }
        if !changed {
            return Ok(None);
        }
        records.encode(&root, nbt).map(Some)
    }
}

fn remove_lighting(body: &mut Tags, legacy: bool, version: i64) -> Result<bool> {
    let mut changed = match LightFlag::for_version(version) {
        LightFlag::Populated => body.remove("LightPopulated").is_some(),
        LightFlag::Absent => false,
        LightFlag::On => body.insert("isLightOn".into(), Value::Byte(0)) != Some(Value::Byte(0)),
    };
    let key = if legacy { "Sections" } else { "sections" };
    if let Some(Value::List(sections)) = body.get_mut(key) {
        for section in sections {
            let Value::Compound(tags) = section else {
                bail!("invalid section")
            };
            changed |= tags.remove("BlockLight").is_some();
            changed |= tags.remove("SkyLight").is_some();
        }
    }
    Ok(changed)
}
