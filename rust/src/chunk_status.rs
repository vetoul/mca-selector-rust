//! Minecraft's MoveNoiseBiomesFix (DataVersion 5116) renamed the generation
//! status. During an upgrade the biome grid still needs to be expanded.
use anyhow::{Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

type Tags = HashMap<String, Value>;

pub(crate) const NOISE_BIOMES: i64 = 5116;

/// Built-in generation stages shared by the editor and the in-memory filter index.
pub const STATUS_NAMES: &[&str] = &[
    "full",
    "empty",
    "noise_biomes",
    "biomes",
    "structure_starts",
    "structure_references",
    "terrain",
    "features",
    "initialize_light",
    "light",
    "spawn",
    "noise",
    "surface",
    "carvers",
    "liquid_carvers",
    "heightmaps",
    "base",
    "carved",
    "decorated",
    "finalized",
    "fullchunk",
    "lighted",
    "liquid_carved",
    "mobs_spawned",
    "postprocessed",
];

// From 18w06a onward status is a generation field. MCA Selector's
// status writer uses namespaced identifiers from DataVersion 3207.
const FIRST_STATUS: i64 = 1466;
const NAMESPACED: i64 = 3207;

pub(crate) fn supported(version: i64, wrapped: bool) -> bool {
    version >= FIRST_STATUS || (version == 0 && !wrapped)
}

pub(crate) fn full(version: i64) -> &'static str {
    if version >= NAMESPACED {
        "minecraft:full"
    } else {
        "full"
    }
}

/// Parse once for a whole edit, including mixed-version selections.
pub(crate) struct Assignment {
    name: String,
    namespaced: Option<String>,
}

impl Assignment {
    pub(crate) fn parse(value: &str) -> Result<Self> {
        let value = value.trim();
        ensure!(!value.is_empty(), "Missing status name");
        if value.starts_with('\'') || value.ends_with('\'') {
            let Some(literal) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) else {
                bail!("Unmatched single quote in status name")
            };
            ensure!(!literal.is_empty(), "Missing status name");
            return Ok(Self {
                name: literal.into(),
                namespaced: None,
            });
        }
        let name = value.strip_prefix("minecraft:").unwrap_or(value);
        ensure!(!name.is_empty(), "Missing status name");
        if STATUS_NAMES.contains(&name) {
            Ok(Self {
                name: name.into(),
                namespaced: Some(format!("minecraft:{name}")),
            })
        } else {
            // Preserve custom namespaces even when the field was unquoted.
            Ok(Self {
                name: value.into(),
                namespaced: None,
            })
        }
    }

    pub(crate) fn apply(
        &self,
        tags: &mut Tags,
        version: i64,
        force: bool,
        prevent_below_zero: bool,
    ) -> Result<bool> {
        let name = if version >= NAMESPACED {
            self.namespaced.as_ref().unwrap_or(&self.name)
        } else {
            &self.name
        };
        let field = key(version);
        match tags.get(field) {
            None if !force => return Ok(false),
            Some(Value::String(current)) if current == name => return Ok(false),
            _ => {}
        }
        transition(tags, version, name, prevent_below_zero)?;
        tags.insert(field.into(), Value::String(name.clone()));
        Ok(true)
    }
}

pub(crate) fn key(version: i64) -> &'static str {
    if version >= NOISE_BIOMES {
        "status"
    } else {
        "Status"
    }
}

pub(crate) fn pending(version: i64, status: Option<&str>) -> bool {
    version >= NOISE_BIOMES && matches!(status, Some("minecraft:noise_biomes" | "noise_biomes"))
}

/// A status edit can switch the active grid. Preserve the saved cells and
/// never silently discard another generation job when retiring the old grid.
fn transition(tags: &mut Tags, version: i64, next: &str, prevent_below_zero: bool) -> Result<()> {
    let expanding = pending(version, tags.get("status").and_then(Value::as_str));
    if expanding == pending(version, Some(next)) {
        return Ok(());
    }
    if expanding && prevent_below_zero {
        prevent_retrogen(tags, version)?;
    }
    if let Some(job) = tags.get("retrogen") {
        let Value::Compound(job) = job else {
            bail!("Invalid retrogen compound");
        };
        let only_biomes = match job.get("statuses_to_rerun") {
            Some(Value::List(items)) if items.len() == 1 => {
                matches!(items[0].as_str(), Some("biomes" | "minecraft:biomes"))
            }
            _ => false,
        };
        ensure!(
            expanding
                && only_biomes
                && job.iter().all(|(name, value)| match name.as_str() {
                    "target_status" | "statuses_to_rerun" => true,
                    "has_below_zero_retrogen" => matches!(value, Value::Byte(0)),
                    _ => false,
                }),
            "Changing Status would discard pending generation. Finish the upgrade in Minecraft first"
        );
        tags.remove("retrogen");
    }
    crate::sections::convert_grids(tags, expanding)
}

pub(crate) fn prevent_retrogen(tags: &mut Tags, version: i64) -> Result<bool> {
    if version < NOISE_BIOMES {
        tags.remove("below_zero_retrogen");
        tags.insert("Status".into(), Value::String("full".into()));
        return Ok(true);
    }
    let convert = pending(version, tags.get("status").and_then(Value::as_str));
    let Some(job) = tags.get_mut("retrogen") else {
        // A new chunk can be generating for the first time at this stage.
        return Ok(false);
    };
    let Value::Compound(job) = job else {
        bail!("Invalid retrogen compound");
    };
    match job.get("has_below_zero_retrogen") {
        None | Some(Value::Byte(0)) => return Ok(false),
        Some(Value::Byte(1)) => {}
        _ => bail!("Invalid below-zero retrogen flag"),
    }
    if convert {
        // The 26.4 upgrade can put the required biome conversion and
        // below-zero terrain generation in the same job. Keep only the
        // conversion so a placeholder plains palette never becomes final.
        job.remove("has_below_zero_retrogen");
        job.remove("missing_bedrock");
        job.entry("target_status".into())
            .or_insert_with(|| Value::String("minecraft:full".into()));
        job.insert(
            "statuses_to_rerun".into(),
            Value::List(vec![Value::String("minecraft:biomes".into())]),
        );
    } else {
        tags.remove("retrogen");
        tags.insert("status".into(), Value::String("minecraft:full".into()));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ordinary_generation_is_not_retrogen() {
        let mut tags = std::collections::HashMap::from([(
            "status".into(),
            fastnbt::nbt!("minecraft:noise_biomes"),
        )]);
        let original = tags.clone();
        assert!(!super::prevent_retrogen(&mut tags, 5141).unwrap());
        assert_eq!(tags, original);
    }
}
