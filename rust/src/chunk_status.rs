//! Minecraft's MoveNoiseBiomesFix (DataVersion 5116) renamed the generation
//! status. During an upgrade the biome grid still needs to be expanded.
use anyhow::{Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

type Tags = HashMap<String, Value>;

pub(crate) const NOISE_BIOMES: i64 = 5116;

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
pub(crate) fn transition(
    tags: &mut Tags,
    version: i64,
    next: Option<&str>,
    prevent_below_zero: bool,
) -> Result<()> {
    let expanding = pending(version, tags.get("status").and_then(Value::as_str));
    if expanding == pending(version, next) {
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
