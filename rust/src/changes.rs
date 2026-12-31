use crate::blocks::{Affected, Outcome, Replacements, split};
pub use crate::blocks::{BlockPropertyError, NumericBlockError, PropertyProblem};
use crate::chunk_status;
pub use crate::chunk_status::PendingGeneration;
pub use crate::heights::{BiomeGridError, UnknownHeightBlock};
use crate::lighting::LightFlag;
use crate::nbt_wire::{NumberEdit, edit_numbers};
use crate::query::{compression, duration, timestamp};
use crate::sections::Sections;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::{HashMap, HashSet};

#[path = "biome_edit.rs"]
mod biome_edit;
pub(crate) use biome_edit::known_biome;
pub use biome_edit::{BiomeMapping, biome_choices};

#[path = "blending.rs"]
mod blending;

#[path = "change_fields.rs"]
pub mod fields;

type Tags = HashMap<String, Value>;

/// These errors involve more than one row. Keep the whole draft editable.
#[derive(Debug, Clone, Copy)]
pub enum VersionConflict {
    Blend,
    Status,
}

impl VersionConflict {
    pub fn message(self) -> &'static str {
        match self {
            Self::Blend => fields::BLEND_CONFLICT,
            Self::Status => fields::STATUS_CONFLICT,
        }
    }
}

impl std::fmt::Display for VersionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for VersionConflict {}

/// Classify a rejected assignment for the native editor while keeping the
/// command-line diagnostic and its chain of causes intact.
#[derive(Debug)]
pub enum FieldError {
    BiomeInput(anyhow::Error),
    StatusInput(anyhow::Error),
    BiomeVersion(anyhow::Error),
    StatusVersion(anyhow::Error),
}

impl FieldError {
    fn reason(&self) -> &anyhow::Error {
        match self {
            Self::BiomeInput(e)
            | Self::StatusInput(e)
            | Self::BiomeVersion(e)
            | Self::StatusVersion(e) => e,
        }
    }
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.reason(), f)
    }
}

impl std::error::Error for FieldError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.reason().source()
    }
}

pub(crate) enum Standalone {
    Native(Box<crate::script::Program>),
    Trusted(Box<TrustedChange>),
}

// Keep the approved startup configuration out of ordinary field edits.
pub(crate) struct TrustedChange {
    pub jar: std::path::PathBuf,
    pub source: String,
    pub config: crate::groovy::ScriptConfig,
    pub selected: bool,
}

#[path = "inline_changes.rs"]
mod inline;
use inline::Inline;

#[derive(Default)]
pub struct Changes {
    pub(crate) standalone: Option<Standalone>,
    pub(crate) timestamp: Option<u32>,
    pub(crate) codec: Option<u8>,
    inline: Option<Box<Inline>>,
    batch: Batch,
}

// A Custom field separates the edits it can observe from the edits that
// consume its result. Header fields never enter the native script scope.
#[derive(Default)]
struct Batch {
    scripts: HashMap<&'static str, crate::script::Program>,
    fields: Vec<(&'static str, Value)>,
    force: bool,
    replacements: Option<Replacements>,
    status: Option<chunk_status::Assignment>,
    fix_status: bool,
    fix_references: bool,
    fix_heights: bool,
    biome: Option<biome_edit::Assignment>,
    lighting: bool,
    entities: bool,
    blend: bool,
    retrogen: bool,
    clear: Option<Sections>,
    structures: HashSet<String>,
}
fn flag(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => bail!("expected true, false, 1 or 0"),
    }
}
fn remove_structures(tags: &mut Tags, names: &HashSet<String>) -> bool {
    let mut changed = false;
    for key in ["structures", "Structures"] {
        if let Some(Value::Compound(metadata)) = tags.get_mut(key) {
            for field in ["References", "references", "starts", "Starts"] {
                if let Some(Value::Compound(records)) = metadata.get_mut(field) {
                    let old = records.len();
                    records.retain(|id, _| !names.contains(crate::structures::canonical_id(id)));
                    changed |= old != records.len();
                }
            }
        }
    }
    changed
}

impl Changes {
    pub fn trusted_groovy(jar: &std::path::Path, source: &str, selected: bool) -> Result<Self> {
        Self::trusted_script(
            crate::groovy::Script {
                jar,
                source,
                config: Default::default(),
            },
            selected,
        )
    }

    pub fn trusted_script(script: crate::groovy::Script<'_>, selected: bool) -> Result<Self> {
        let crate::groovy::Script {
            jar,
            source,
            config,
        } = script;
        ensure!(
            !source.trim().is_empty() && source.len() <= 65536,
            "Expected a script up to 64 KiB"
        );
        // Launch only after the writer validates the inputs and destination.
        Ok(Self {
            standalone: Some(Standalone::Trusted(Box::new(TrustedChange {
                jar: jar.to_owned(),
                source: source.to_owned(),
                config,
                selected,
            }))),
            ..Default::default()
        })
    }

    pub fn parse(s: &str, force: bool) -> Result<Self> {
        Self::parse_located(s, force, &mut None)
    }

    // Attribute a failed assignment without running a second parse or compiling
    // scripts twice. Cross-field constraints belong to the whole command.
    fn parse_located<'a>(
        s: &'a str,
        force: bool,
        row: &mut Option<(usize, &'a str)>,
    ) -> Result<Self> {
        let mut changes = Self::default();
        if let Some(text) = s.trim_start().strip_prefix("Script:") {
            changes.standalone = Some(Standalone::Native(Box::new(
                crate::script::Program::standalone(text, crate::script::Purpose::Change)?,
            )));
            return Ok(changes);
        }
        let mut out = Batch {
            force,
            ..Default::default()
        };
        let mut has_replacements = false;
        for (index, clause) in split(s, ',')?.into_iter().enumerate() {
            *row = Some((index, clause));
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
                "status" => {
                    out.status =
                        Some(chunk_status::Assignment::parse(v).map_err(FieldError::StatusInput)?)
                }
                "timestamp" => changes.timestamp = Some(timestamp(v)? as u32),
                "compression" => {
                    let codec = compression(v)? as u8;
                    ensure!(matches!(codec & 127, 1..=4), "unsupported codec {v}");
                    changes.codec = Some(codec);
                }
                "biome" => {
                    out.biome =
                        Some(biome_edit::Assignment::parse(v).map_err(FieldError::BiomeInput)?)
                }
                "removelightinginfo" => out.lighting = flag(v)?,
                "deleteentities" => out.entities = flag(v)?,
                "deletesections" if !v.trim().is_empty() => {
                    if let Some(sections) = &mut out.clear {
                        sections.add_ranges(v)?;
                    } else {
                        out.clear = Some(Sections::parse(v, 0)?);
                    }
                }
                "deletestructurereference" => {
                    for name in v.split(',') {
                        out.structures.insert(crate::structures::parse_name(name)?);
                    }
                }
                "custom" => {
                    ensure!(changes.inline.is_none(), fields::DuplicateField("Custom"));
                    let program = crate::script::Program::compile(&v.replace("\\\"", "\""))?;
                    out.simplify();
                    changes.inline = Some(Box::new(Inline::new(out, program)));
                    out = Batch {
                        force,
                        ..Default::default()
                    };
                }
                name @ ("customentities" | "custompoi") => {
                    let layer = if name == "customentities" {
                        "entities"
                    } else {
                        "poi"
                    };
                    let program = crate::script::Program::compile(&v.replace("\\\"", "\""))?;
                    ensure!(
                        !changes
                            .inline
                            .as_ref()
                            .is_some_and(|i| i.before.scripts.contains_key(layer))
                            && out.scripts.insert(layer, program).is_none(),
                        fields::DuplicateField(if layer == "entities" {
                            "CustomEntities"
                        } else {
                            "CustomPOI"
                        })
                    );
                }
                "replaceblocks" => {
                    ensure!(!has_replacements, fields::DuplicateField("ReplaceBlocks"));
                    has_replacements = true;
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
        *row = None;
        out.simplify();
        changes.batch = out;
        let version_change =
            |batch: &Batch| batch.fields.iter().any(|(name, _)| *name == "DataVersion");
        ensure!(
            !changes.forces_blending() || !changes.any_batch(version_change),
            VersionConflict::Blend
        );
        ensure!(
            !changes.any_batch(|b| b.status.is_some() || b.fix_status)
                || !changes.any_batch(version_change),
            VersionConflict::Status
        );
        Ok(changes)
    }

    fn any_batch(&self, test: impl Fn(&Batch) -> bool) -> bool {
        test(&self.batch) || self.inline.as_ref().is_some_and(|i| test(&i.before))
    }

    pub fn forces_blending(&self) -> bool {
        self.any_batch(|b| b.blend)
    }

    pub(crate) fn joins_layers(&self) -> bool {
        self.standalone.is_some()
            || self.inline.is_some()
            || self.batch.replacements.is_some()
            || self.batch.entities
    }

    pub(crate) fn only_clear_entities(&self) -> bool {
        self.inline.is_none()
            && self.batch.entities
            && self.batch.fields.is_empty()
            && self.batch.simple_fields()
    }

    pub(crate) fn applies_to(&self, layer: &str) -> bool {
        self.needs_nbt(layer) || self.timestamp.is_some()
    }

    pub(crate) fn needs_nbt(&self, layer: &str) -> bool {
        self.codec.is_some()
            || self.inline.as_ref().is_some_and(|i| i.uses(layer))
            || self.any_batch(|batch| batch.needs_nbt(layer))
    }

    #[cfg(test)]
    pub(crate) fn apply(
        &self,
        nbt: &[u8],
        layer: &str,
        chunk: (i32, i32),
        sites: Option<&mut Affected>,
    ) -> Result<Option<Vec<u8>>> {
        let mut bytes = nbt.to_vec();
        Ok(self
            .apply_to_buffer(&mut bytes, layer, chunk, sites)?
            .then_some(bytes))
    }

    /// The writer owns this scratch buffer. Fixed-width edits can reuse it
    /// after validation, and structural edits replace it only after encoding.
    pub(crate) fn apply_to_buffer(
        &self,
        nbt: &mut Vec<u8>,
        layer: &str,
        chunk: (i32, i32),
        sites: Option<&mut Affected>,
    ) -> Result<bool> {
        ensure!(self.inline.is_none(), "Custom needs the complete chunk");
        if layer == "region"
            && self.batch.simple_fields()
            && !self.batch.entities
            && !self.batch.fields.is_empty()
        {
            match edit_numbers(nbt, &self.batch.fields, self.batch.force)? {
                NumberEdit::Unchanged => return Ok(false),
                NumberEdit::Patched => return Ok(true),
                NumberEdit::Rebuild => {}
            }
        }
        if let Some(edited) = self.batch.apply(nbt, layer, chunk, sites)? {
            *nbt = edited;
            return Ok(true);
        }
        Ok(false)
    }
}

impl Batch {
    fn simplify(&mut self) {
        // Keep identity rules in mixed lists for legacy overlap checks.
        if self
            .replacements
            .as_ref()
            .is_some_and(Replacements::is_identity)
        {
            self.replacements = None;
        }
    }

    fn needs_nbt(&self, layer: &str) -> bool {
        self.scripts.contains_key(layer)
            || (layer != "entities" && self.replacements.is_some())
            || (layer == "region" && (self.fix_status || self.fix_heights || self.fix_references))
            || self.clear.is_some()
            || (layer == "entities" && self.entities)
            || (layer == "region"
                && (!self.fields.is_empty()
                    || self.status.is_some()
                    || !self.structures.is_empty()
                    || self.biome.is_some()
                    || self.lighting
                    || self.entities
                    || self.blend
                    || self.retrogen))
    }
    // Only scalar fields and DeleteEntities have shortcuts that don't
    // require materializing a full terrain tree.
    fn simple_fields(&self) -> bool {
        self.scripts.is_empty()
            && self.status.is_none()
            && !self.fix_status
            && !self.fix_references
            && !self.fix_heights
            && self.replacements.is_none()
            && self.clear.is_none()
            && self.structures.is_empty()
            && self.biome.is_none()
            && !self.lighting
            && !self.blend
            && !self.retrogen
    }

    fn apply(
        &self,
        nbt: &[u8],
        layer: &str,
        chunk: (i32, i32),
        sites: Option<&mut Affected>,
    ) -> Result<Option<Vec<u8>>> {
        ensure!(!self.entities, "DeleteEntities needs the complete chunk");
        let script = self.scripts.get(layer);
        if script.is_none()
            && self.clear.is_none()
            && ((layer == "poi" && sites.is_none()) || layer == "entities")
        {
            return Ok(None);
        }
        if self.simple_fields() && self.fields.is_empty() {
            return Ok(None);
        }
        let mut records = crate::nbt_wire::Records::default();
        let (root, changed) = self.edit(
            crate::nbt_wire::editable(nbt)?,
            layer,
            chunk,
            sites,
            &mut records,
        )?;
        changed.then(|| records.encode(&root, nbt)).transpose()
    }

    fn edit(
        &self,
        mut root: Value,
        layer: &str,
        chunk: (i32, i32),
        sites: Option<&mut Affected>,
        records: &mut crate::nbt_wire::Records,
    ) -> Result<(Value, bool)> {
        let span = if layer == "region" && (self.fix_heights || self.replacements.is_some()) {
            Some(crate::heights::Span::read(&root)?)
        } else {
            None
        };
        let mut changed = match &self.clear {
            Some(sections) => sections.clear(&mut root, layer, records)?,
            None => false,
        };
        if let Some(program) = self.scripts.get(layer) {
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
            if self.biome.is_some() {
                crate::legacy::biome_body(map, version)?;
            }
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
                let current = tags.get(name);
                if (current.is_some() || self.force) && current != Some(value) {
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
            changed |= affected.clean_poi(body, chunk, records)?;
        }
        if layer == "region" {
            let supports_status = chunk_status::supported(version, legacy);
            if supports_status && let Some(status) = &self.status {
                let placeholder = crate::legacy::biome_placeholder(body, version);
                changed |= status.apply(body, version, self.force, self.retrogen)?;
                if placeholder && !crate::legacy::biome_placeholder(body, version) {
                    ensure!(
                        self.force && self.biome.is_some(),
                        "chunk {chunk:?} has no biome columns. Supply Biome and --force when changing its status"
                    );
                    // The forced biome edit below initializes missing columns.
                    body.remove("Biomes");
                }
            }
            if self.fix_status
                && supports_status
                && matches!(body.get(if legacy{"Sections"}else{"sections"}),Some(Value::List(list)) if !list.is_empty())
                && let Some(Value::String(status)) = body.get_mut(chunk_status::key(version))
                && matches!(status.as_str(), "empty" | "minecraft:empty")
            {
                *status = chunk_status::full(version).into();
                changed = true;
            }
            let replaced = match &self.replacements {
                Some(rules) => {
                    let span = span.context("missing terrain dimensions")?;
                    rules.prepare_air(body, version, span)?;
                    rules.apply(body, version, chunk, legacy.then_some(span), records, sites)?
                }
                None => Outcome::Unchanged,
            };
            changed |= replaced != Outcome::Unchanged;
            if self.fix_heights || replaced == Outcome::CheckHeights {
                changed |= crate::heights::repair(
                    body,
                    span.context("missing terrain dimensions")?,
                    self.fix_heights,
                )
                .with_context(|| format!("Repairing heightmaps in chunk {chunk:?}"))?;
            }
            if let Some(biome) = &self.biome {
                changed |= biome_edit::apply(body, legacy, version, biome, self.force)?;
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
        Ok((root, changed))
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
