//! Version-aware changes to numeric biome columns, 3D grids and palettes.
use super::Tags;
use crate::{legacy, query::get};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{ByteArray, IntArray, Value};

/// Parse once per edit. A numeric ID resolves to different names across the
/// 1.18 snapshots, while named palettes are shared across the whole selection.
pub(super) enum Assignment {
    Number(i32),
    Named {
        palette: Value,
        numeric: Option<i32>,
    },
}

impl Assignment {
    pub(super) fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        let name = if input.starts_with('\'') || input.ends_with('\'') {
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
            numeric: legacy::biome_id(&full),
            palette: Value::List(vec![Value::String(full)]),
        })
    }

    fn number(&self) -> Option<i32> {
        match self {
            Self::Number(id) => Some(*id),
            Self::Named { numeric, .. } => *numeric,
        }
    }

    fn palette(&self, version: i64) -> Result<std::borrow::Cow<'_, Value>> {
        use std::borrow::Cow;
        match self {
            Self::Named { palette, .. } => Ok(Cow::Borrowed(palette)),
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
    if version >= 2694
        && let Some(Value::List(rows)) = body.get("PostProcessing")
        && !rows.is_empty()
    {
        ensure!(rows.len() <= 256, "Unexpected post-processing height");
        return Ok(64 * rows.len());
    }
    if !(2694..2709).contains(&version) {
        return Ok(1024);
    }
    // 21w06a through 21w14a allowed nonstandard vertical ranges.
    let Some(Value::List(sections)) = body.get("Sections") else {
        bail!("No section range for biome grid");
    };
    let mut heights = sections.iter().filter_map(|s| match s {
        Value::Compound(tags) if tags.len() > 1 => tags.get("Y")?.as_i64(),
        _ => None,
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

fn byte_id(id: i32) -> Result<i8> {
    if id == -1 {
        return Ok(-1);
    }
    Ok(u8::try_from(id).context("Biome ID out of byte range")? as i8)
}

fn numeric(body: &mut Tags, version: i64, assignment: &Assignment, force: bool) -> Result<bool> {
    let placeholder = legacy::biome_placeholder(body, version);
    if !force && (placeholder || !body.contains_key("Biomes")) {
        return Ok(false);
    }
    let id = assignment.number().context("Unknown numeric biome ID")?;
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
            let value = byte_id(id)?;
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
                Value::ByteArray(ByteArray::new(vec![byte_id(id)?; 256]))
            } else {
                Value::IntArray(IntArray::new(vec![id; grid_size(body, version)?]))
            };
            body.insert("Biomes".into(), array);
        }
        _ => bail!("Invalid legacy biome array"),
    }
    Ok(true)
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
    let Some(sections) = body.get_mut(key) else {
        return Ok(false);
    };
    let Value::List(sections) = sections else {
        bail!("Invalid section list")
    };
    let palette = assignment.palette(version)?;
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
        let value = if force {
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
        // Uniform palettes need no packed indices. Preserve extension tags.
        changed |= storage.remove("data").is_some();
        if storage.get("palette") != Some(palette.as_ref()) {
            storage.insert("palette".into(), palette.as_ref().clone());
            changed = true;
        }
    }
    Ok(changed)
}
