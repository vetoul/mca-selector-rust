//! Version-aware changes to numeric biome columns, 3D grids and palettes.
use super::{FieldError, Tags};
use crate::heights::{SavedSections, has_terrain, section_coordinate};
use crate::{legacy, query::get};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{ByteArray, IntArray, Value};

// First default registries with these palette names. Optional experimental
// packs can provide a name earlier through the explicit literal syntax.
const ADDED_BIOMES: &[(&str, i64)] = &[
    ("deep_dark", 3080),
    ("mangrove_swamp", 3088),
    ("cherry_grove", 3442),
    ("pale_garden", 4174),
    ("sulfur_caves", 4883),
    ("dappled_forest", 4998),
    ("ice_caves", 5122),
];

pub(crate) fn known_biome(path: &str) -> bool {
    legacy::named_biome(path).is_some() || ADDED_BIOMES.iter().any(|&(name, _)| name == path)
}

/// A numeric lookup key can represent several historical names. Some
/// keys are compatibility mappings, never stored in vanilla numeric grids.
#[derive(Clone, Copy, Debug)]
pub enum BiomeMapping {
    Id { id: i32, current: &'static str },
    Palette { since: i64 },
}

/// Built-in names accepted by both Biome fields and filters. Omit the
/// invalid numeric sentinel, which has no usable palette equivalent.
pub fn biome_choices() -> impl Iterator<Item = (&'static str, BiomeMapping)> {
    legacy::biome_names()
        .filter_map(|(name, id)| {
            let current = legacy::biome_name(id, i64::MAX)?;
            Some((name, BiomeMapping::Id { id, current }))
        })
        .chain(
            ADDED_BIOMES
                .iter()
                .map(|&(name, since)| (name, BiomeMapping::Palette { since })),
        )
}

pub(super) enum Name {
    Mapped(&'static str, i32),
    Added(&'static str, i64),
    Literal(i32),
    Custom(String),
}

impl Name {
    fn parse(full: &str, quoted: bool) -> Result<Self> {
        let Some(path) = full.strip_prefix("minecraft:") else {
            return Ok(Self::Custom(full.to_owned()));
        };
        let entry = legacy::named_biome(path);
        if quoted {
            return Ok(match entry {
                Some((_, id)) => Self::Literal(id),
                None => Self::Custom(full.to_owned()),
            });
        }
        if let Some((name, id)) = entry {
            return Ok(Self::Mapped(name, id));
        }
        if let Some(&(name, since)) = ADDED_BIOMES.iter().find(|(name, _)| *name == path) {
            return Ok(Self::Added(name, since));
        }
        bail!("Unknown biome {full}. Check the spelling or single-quote a data pack name")
    }

    fn check_palette(&self, version: i64) -> Result<()> {
        if version == 0 {
            return Ok(());
        }
        match *self {
            Self::Literal(_) | Self::Custom(_) => {}
            Self::Added(name, since) => ensure!(
                version >= since,
                "Biome {name} requires DataVersion {since} or later, found {version}"
            ),
            Self::Mapped(name, id) => {
                let Some(canonical) = legacy::biome_name(id, version) else {
                    bail!("Biome {name} has no palette name at DataVersion {version}")
                };
                ensure!(
                    canonical == name,
                    "Biome {name} is unavailable at DataVersion {version}. Use {canonical} or Biome={id} for version-specific names"
                );
            }
        }
        Ok(())
    }
}

/// Parse once per edit. A numeric ID resolves to different names across the
/// 1.18 snapshots, while named palettes are shared across the whole selection.
pub(super) enum Assignment {
    Number(i32),
    Named { palette: Value, name: Name },
}

impl Assignment {
    pub(super) fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        let quoted = input.starts_with('\'') || input.ends_with('\'');
        let name = if quoted {
            input
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .context("unmatched quote in biome name")?
        } else {
            input
        };
        let digits = name.strip_prefix(['-', '+']).unwrap_or(name);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Self::Number(name.parse().context("biome ID out of range")?));
        }

        let full = crate::blocks::resource_id(&name.to_ascii_lowercase(), "biome")?;
        Ok(Self::Named {
            name: Name::parse(&full, quoted)?,
            palette: Value::List(vec![Value::String(full)]),
        })
    }

    fn number(&self, version: i64) -> Result<i32> {
        // Raw IDs and explicitly quoted names can target modded registries.
        // Unquoted aliases follow the ID, even across a vanilla rename.
        let (name, id) = match self {
            Self::Number(id) => return Ok(*id),
            Self::Named { name, .. } => match *name {
                Name::Literal(id) => return Ok(id),
                Name::Custom(ref name) => {
                    bail!("Unknown numeric biome ID for {name} at DataVersion {version}")
                }
                Name::Mapped(name, id) => (name, id),
                Name::Added(name, _) => {
                    bail!("Biome {name} has no numeric ID at DataVersion {version}")
                }
            },
        };
        let first = match id {
            127 => 127,        // 15w37a
            40..=43 => 1466,   // 18w06a
            44..=50 => 1470,   // 18w08a
            168..=169 => 1902, // 18w43a
            170..=172 => 2504, // 20w06a
            173 => 2525,       // 20w15a
            174 => 2685,       // 20w49a
            175 => 2699,       // 21w10a
            // The 1.18 mountain IDs are used to translate numeric filters
            // to palettes. They never shipped in a numeric biome array.
            177..=182 => bail!("Biome {name} has no standard numeric ID at DataVersion {version}"),
            _ => return Ok(id),
        };
        ensure!(
            version >= first,
            "Biome {name} (ID {id}) requires DataVersion {first} or later, found {version}"
        );
        Ok(id)
    }

    fn palette(&self, version: i64) -> Result<std::borrow::Cow<'_, Value>> {
        use std::borrow::Cow;
        match self {
            Self::Named { palette, name } => {
                name.check_palette(version)?;
                Ok(Cow::Borrowed(palette))
            }
            Self::Number(id) => {
                let name = legacy::biome_name(*id, version).with_context(|| {
                    format!("No biome name for ID {id} at DataVersion {version}")
                })?;
                Ok(Cow::Owned(Value::List(vec![Value::String(format!(
                    "minecraft:{name}"
                ))])))
            }
        }
    }
}

fn grid_size(body: &Tags, version: i64) -> Result<usize> {
    if version < 2203 {
        return Ok(256);
    }
    if let Some(layers) = crate::heights::processing_layers(body, version)? {
        return Ok(64 * layers);
    }
    if !(2694..2709).contains(&version) {
        return Ok(1024);
    }
    // 21w06a through 21w14a allowed nonstandard vertical ranges.
    let Some(Value::List(sections)) = body.get("Sections") else {
        bail!("No section range for biome grid");
    };
    // Light-only boundary rows can sit just outside the buildable range.
    let mut heights = sections.iter().filter_map(|s| {
        let Value::Compound(tags) = s else {
            return None;
        };
        if crate::heights::light_marker(tags) {
            return None;
        }
        tags.get("Y")?.as_i64()
    });
    let first = heights
        .next()
        .context("No occupied sections for biome grid")?;
    let (min, max) = heights.fold((first, first), |(min, max), y| (min.min(y), max.max(y)));
    let min = body.get("yPos").and_then(Value::as_i64).unwrap_or(min);
    ensure!(
        min >= -128 && min <= max && max <= 127,
        "Invalid biome grid bounds"
    );
    Ok((max - min + 1) as usize * 64)
}

fn byte_id(id: i32, version: i64) -> Result<i8> {
    if id == -1 {
        return Ok(-1);
    }
    let byte = u8::try_from(id)
        .with_context(|| format!("Biome ID out of byte range ({id}) at DataVersion {version}"))
        .map_err(FieldError::BiomeVersion)?;
    Ok(byte as i8)
}

fn numeric(body: &mut Tags, version: i64, assignment: &Assignment, force: bool) -> Result<bool> {
    let placeholder = legacy::biome_placeholder(body, version);
    if !force && (placeholder || !body.contains_key("Biomes")) {
        return Ok(false);
    }
    let id = assignment
        .number(version)
        .map_err(FieldError::BiomeVersion)?;
    match body.get_mut("Biomes") {
        Some(Value::IntArray(ids))
            if (64..=64 * 256).contains(&ids.len()) && ids.len().is_multiple_of(64) =>
        {
            if ids.iter().all(|v| *v == id) {
                return Ok(false);
            }
            ids.fill(id);
        }
        Some(Value::ByteArray(ids)) if ids.len() == 256 => {
            let value = byte_id(id, version)?;
            if ids.iter().all(|v| *v == value) {
                return Ok(false);
            }
            ids.fill(value);
        }
        Some(Value::IntArray(ids)) if placeholder => {
            *ids = IntArray::new(vec![id; 256]);
        }
        None => {
            let array = if version < 1466 {
                Value::ByteArray(ByteArray::new(vec![byte_id(id, version)?; 256]))
            } else {
                Value::IntArray(IntArray::new(vec![id; grid_size(body, version)?]))
            };
            body.insert("Biomes".into(), array);
        }
        _ => bail!("Invalid legacy biome array"),
    }
    Ok(true)
}

// Lighting can spill into the sections immediately outside the build
// range. Creating a biome palette there would turn a marker into terrain.
fn can_create_palette(tags: &Tags, saved: SavedSections) -> Result<bool> {
    let terrain = has_terrain(tags);
    if let Some(min) = saved.min {
        let y = tags
            .get("Y")
            .and_then(section_coordinate)
            .context("invalid section Y for biome creation")?;
        if y < min || saved.end.is_some_and(|end| y >= end) {
            ensure!(
                !terrain,
                "terrain outside saved height range for biome creation"
            );
            return Ok(false);
        }
        if saved.end.is_some() {
            return Ok(true);
        }
    }
    // Without a complete range, preserve light-only rows. A section with
    // block states or a pending biome grid is still real terrain.
    Ok(terrain || !(tags.contains_key("SkyLight") || tags.contains_key("BlockLight")))
}

pub(super) fn apply(
    body: &mut Tags,
    wrapped: bool,
    version: i64,
    assignment: &Assignment,
    force: bool,
) -> Result<bool> {
    // 21w37a already used section palettes, still under Level.Sections.
    let key = if wrapped { "Sections" } else { "sections" };
    if body.contains_key("Biomes") || (wrapped && version < 2834) {
        let palettes = matches!(body.get(key),Some(Value::List(rows))
            if rows.iter().any(|s|get(s,"biomes").is_some()));
        ensure!(!palettes, "Ambiguous biome layout");
        return numeric(body, version, assignment, force);
    }
    let pending = crate::chunk_status::pending(version, body.get("status").and_then(Value::as_str));
    let saved = force.then(|| SavedSections::read(body)).transpose()?;
    let Some(sections) = body.get_mut(key) else {
        return Ok(false);
    };
    let Value::List(sections) = sections else {
        bail!("Invalid section list")
    };
    let mut replacement = None;
    let mut changed = false;
    for section in sections {
        let Value::Compound(tags) = section else {
            bail!("Invalid section")
        };
        // The game upscales noise_biomes after a 26.4 upgrade. An existing
        // biomes palette may only be a temporary plains placeholder.
        let key = if pending && (force || tags.contains_key("noise_biomes")) {
            "noise_biomes"
        } else {
            "biomes"
        };
        let value = if let Some(saved) = saved {
            if !tags.contains_key(key) && !can_create_palette(tags, saved)? {
                continue;
            }
            tags.entry(key.into())
                .or_insert_with(|| Value::Compound(Tags::new()))
        } else if let Some(value) = tags.get_mut(key) {
            value
        } else {
            continue;
        };
        let Value::Compound(storage) = value else {
            bail!("Invalid section biomes")
        };
        // Validate once, and only when this chunk has a grid to edit.
        let palette = match &replacement {
            Some(value) => value,
            None => replacement.insert(
                assignment
                    .palette(version)
                    .map_err(FieldError::BiomeVersion)?,
            ),
        };
        // Uniform palettes need no packed indices. Preserve extension tags.
        changed |= storage.remove("data").is_some();
        if storage.get("palette") != Some(palette.as_ref()) {
            storage.insert("palette".into(), palette.as_ref().clone());
            changed = true;
        }
    }
    Ok(changed)
}
