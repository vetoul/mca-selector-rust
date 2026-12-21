//! Minecraft's MoveNoiseBiomesFix (DataVersion 5116) renamed the generation
//! status. During an upgrade the biome grid still needs to be expanded.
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

pub(crate) fn prevent_retrogen(
    tags: &mut std::collections::HashMap<String, fastnbt::Value>,
    version: i64,
) -> anyhow::Result<bool> {
    use fastnbt::Value;
    if version < NOISE_BIOMES {
        tags.remove("below_zero_retrogen");
        tags.insert("Status".into(), Value::String("full".into()));
    } else if !tags.contains_key("retrogen") {
        // A new chunk can be generating for the first time at this stage.
        return Ok(false);
    } else if pending(version, tags.get("status").and_then(Value::as_str)) {
        // The 26.4 upgrade can put the required biome conversion and
        // below-zero terrain generation in the same job. Keep only the
        // conversion so a placeholder plains palette never becomes final.
        let Some(Value::Compound(job)) = tags.get_mut("retrogen") else {
            anyhow::bail!("Invalid retrogen compound")
        };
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
