//! Minecraft's MoveNoiseBiomesFix (DataVersion 5116) renamed the generation
//! status. During an upgrade the biome grid still needs to be expanded.
use anyhow::{Context, Result, bail, ensure};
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

// Registry boundaries from the game clients. Some stages changed before the
// matching save upgrade ran (notably 23w16a). Do not apply upgrade aliases to
// earlier terrain stages: a genuine upgrade can also clear block data.
const NEW_STAGES: i64 = 1911;
const NEW_LIGHTING: i64 = 3449;
const MERGED_TERRAIN: i64 = 5013;

fn valid_stage(stage: &str, version: i64) -> bool {
    // A flat, unversioned input still supports editing by explicit name.
    if version == 0 {
        return true;
    }
    match stage {
        "empty" | "full" => true,
        "postprocessed" => version < 1901,
        "liquid_carved" => (1470..NEW_STAGES).contains(&version),
        "base" | "carved" | "decorated" | "lighted" | "mobs_spawned" | "finalized"
        | "fullchunk" => version < NEW_STAGES,
        "biomes" => version >= 1901,
        "structure_starts" | "structure_references" => version >= 1907,
        "noise" => (1901..MERGED_TERRAIN).contains(&version),
        "surface" | "carvers" => (NEW_STAGES..MERGED_TERRAIN).contains(&version),
        "liquid_carvers" | "heightmaps" => (NEW_STAGES..NEW_LIGHTING).contains(&version),
        "features" | "light" | "spawn" => version >= NEW_STAGES,
        "initialize_light" => version >= NEW_LIGHTING,
        "terrain" => version >= MERGED_TERRAIN,
        "noise_biomes" => version >= NOISE_BIOMES,
        _ => false,
    }
}

/// Level chunks used two completion tags before the generation stages
/// were renamed. Keep Status queries literal, but count neighbors for both.
pub(crate) fn finished(stage: &str, version: i64) -> bool {
    match stage {
        "full" => true,
        "fullchunk" | "postprocessed" => version >= FIRST_STATUS && valid_stage(stage, version),
        _ => false,
    }
}

pub(crate) fn full(version: i64) -> &'static str {
    match version {
        FIRST_STATUS..NEW_STAGES => "fullchunk",
        NAMESPACED.. => "minecraft:full",
        _ => "full",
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
        ensure!(
            STATUS_NAMES.contains(&name),
            "Unknown status {value:?}. Choose a generation stage or single-quote a custom name"
        );
        Ok(Self {
            name: name.into(),
            namespaced: Some(format!("minecraft:{name}")),
        })
    }

    pub(crate) fn apply(
        &self,
        tags: &mut Tags,
        version: i64,
        force: bool,
        prevent_below_zero: bool,
    ) -> Result<bool> {
        let field = key(version);
        let current = tags.get(field);
        if !force && current.is_none() {
            return Ok(false);
        }
        let name = match &self.namespaced {
            None => self.name.as_str(), // Explicit single-quoted literal.
            Some(_) if self.name == "full" => full(version),
            Some(qualified) => {
                if !valid_stage(&self.name, version) {
                    bail!(crate::changes::FieldError::StatusVersion(anyhow::anyhow!(
                        "Chunk status {:?} is unavailable in DataVersion {version}",
                        self.name
                    )));
                }
                if version >= NAMESPACED {
                    qualified.as_str()
                } else {
                    &self.name
                }
            }
        };
        if current.and_then(Value::as_str) == Some(name) {
            return Ok(false);
        }
        transition(tags, version, name, prevent_below_zero)?;
        tags.insert(field.into(), Value::String(name.into()));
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

/// The map shows a translated hint and retains the precise field in Details.
#[derive(Debug)]
pub struct PendingGeneration;

impl std::fmt::Display for PendingGeneration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Edit would discard pending generation. Check the chunk before editing")
    }
}

impl std::error::Error for PendingGeneration {}

fn generation_stage(value: &Value, version: i64) -> Result<&str> {
    let id = value.as_str().context("Expected a generation stage name")?;
    let stage = id.strip_prefix("minecraft:").unwrap_or(id);
    ensure!(
        valid_stage(stage, version),
        "Unknown generation stage {id:?}"
    );
    Ok(stage)
}

/// Minecraft can schedule every stage through the target when regenerating
/// below zero. A biome conversion alone is only allowed to retire `biomes`.
/// Reject unknown jobs before removing fields or changing the stage list.
fn check_job(job: &Tags, version: i64, below_zero: bool) -> Result<()> {
    let target = job
        .get("target_status")
        .context("Missing retrogen target_status")?;
    generation_stage(target, version).context("Invalid retrogen target_status")?;
    let Some(Value::List(stages)) = job.get("statuses_to_rerun") else {
        bail!("Expected a retrogen statuses_to_rerun list");
    };
    for stage in stages {
        let name =
            generation_stage(stage, version).context("Invalid retrogen statuses_to_rerun")?;
        ensure!(
            below_zero || name == "biomes",
            "Scheduled generation stage {name:?}"
        );
    }
    ensure!(
        below_zero || stages.len() == 1,
        "Expected only the biome conversion"
    );
    for (key, value) in job {
        match key.as_str() {
            "target_status" | "statuses_to_rerun" => {}
            "has_below_zero_retrogen" if value == &Value::Byte(i8::from(below_zero)) => {}
            "missing_bedrock" if below_zero && matches!(value, Value::LongArray(_)) => {}
            _ => bail!("Unexpected retrogen field {key:?}"),
        }
    }
    Ok(())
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
        ensure!(expanding, PendingGeneration);
        check_job(job, version, false).context(PendingGeneration)?;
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
    check_job(job, version, true).context(PendingGeneration)?;
    if convert {
        // The 26.4 upgrade can put the required biome conversion and
        // below-zero terrain generation in the same job. Keep only the
        // conversion so a placeholder plains palette never becomes final.
        job.remove("has_below_zero_retrogen");
        job.remove("missing_bedrock");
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
    fn game_registries_and_version_boundaries() {
        use super::{Assignment, STATUS_NAMES, Tags, key};
        let early = "empty base carved decorated lighted mobs_spawned finalized fullchunk";
        let classic =
            "empty structure_starts structure_references biomes features light spawn full";
        let modern = format!("{classic} initialize_light");
        for (version, registry) in [
            (1466, format!("{early} postprocessed")),
            (1469, format!("{early} postprocessed")),
            (1470, format!("{early} liquid_carved postprocessed")),
            (1631, format!("{early} liquid_carved postprocessed")),
            (1901, format!("{early} liquid_carved biomes noise")),
            (
                1907,
                format!("{early} liquid_carved biomes noise structure_starts structure_references"),
            ),
            (
                1910,
                format!("{early} liquid_carved biomes noise structure_starts structure_references"),
            ),
            (
                1911,
                format!("{classic} noise surface carvers liquid_carvers heightmaps"),
            ),
            (
                3448,
                format!("{classic} noise surface carvers liquid_carvers heightmaps"),
            ),
            (3449, format!("{modern} noise surface carvers")),
            (5012, format!("{modern} noise surface carvers")),
            (5013, format!("{modern} terrain")),
            (5115, format!("{modern} terrain")),
            (5116, format!("{modern} terrain noise_biomes")),
            (5141, format!("{modern} terrain noise_biomes")),
        ] {
            let mut actual = std::collections::BTreeSet::new();
            for &stage in STATUS_NAMES {
                let mut tags = Tags::new();
                let change = Assignment::parse(&format!("minecraft:{stage}")).unwrap();
                assert!(!change.apply(&mut tags, version, false, false).unwrap());
                match change.apply(&mut tags, version, true, false) {
                    Ok(true) => {
                        let name = tags[key(version)].as_str().unwrap();
                        let bare = name.strip_prefix("minecraft:");
                        assert_eq!(bare.is_some(), version >= 3207);
                        let expected = if stage == "full" && version < 1911 {
                            "fullchunk"
                        } else {
                            stage
                        };
                        assert_eq!(bare.unwrap_or(name), expected);
                        actual.insert(expected);
                    }
                    Ok(false) => panic!("{version} {stage}"),
                    Err(err) => {
                        assert!(tags.is_empty());
                        assert!(err.to_string().contains(&format!("DataVersion {version}")));
                    }
                }
            }
            assert_eq!(actual, registry.split_whitespace().collect(), "{version}");
        }
    }

    #[test]
    fn verify_generation_steps_before_retiring_a_job() {
        use super::{PendingGeneration, Tags, prevent_retrogen, transition};
        use fastnbt::{Value, nbt};

        // A below-zero upgrade can schedule the entire remaining generation pipeline.
        let Value::Compound(base) = nbt!({
            "target_status":"minecraft:full",
            "statuses_to_rerun":["minecraft:biomes","minecraft:terrain","minecraft:features",
                "minecraft:initialize_light","minecraft:light","minecraft:spawn","minecraft:full"],
            "has_below_zero_retrogen":1i8,
            "missing_bedrock":[L;42]
        }) else {
            unreachable!()
        };
        let pending = |job| {
            Tags::from([
                ("status".into(), nbt!("minecraft:noise_biomes")),
                ("retrogen".into(), Value::Compound(job)),
            ])
        };
        let mut valid = pending(base.clone());
        assert!(prevent_retrogen(&mut valid, 5141).unwrap());
        assert_eq!(
            valid["retrogen"],
            nbt!({
                "target_status":"minecraft:full", "statuses_to_rerun":["minecraft:biomes"]
            })
        );

        for (key, value) in [
            ("target_status", nbt!("mod:full")),
            ("target_status", nbt!(1i8)),
            ("statuses_to_rerun", nbt!("minecraft:terrain")),
            (
                "statuses_to_rerun",
                nbt!(["minecraft:biomes", "mod:terrain"]),
            ),
            ("statuses_to_rerun", nbt!(["biomes", "future_stage"])),
            ("statuses_to_rerun", nbt!([1, 2])),
            ("missing_bedrock", nbt!({"work":1})),
            ("mod:tasks", nbt!([42])),
        ] {
            let mut job = base.clone();
            job.insert(key.into(), value);
            let mut tags = pending(job);
            let before = tags.clone();
            let err = prevent_retrogen(&mut tags, 5141).unwrap_err();
            assert!(err.is::<PendingGeneration>(), "{err:#}");
            assert_eq!(tags, before, "{key}");
        }

        // A biome-only job is left alone by PreventRetrogen. It must still be
        // checked if a direct Status change would discard the target.
        let mut tags = pending(Tags::from([
            ("target_status".into(), nbt!("mod:full")),
            ("statuses_to_rerun".into(), nbt!(["biomes"])),
        ]));
        let before = tags.clone();
        assert!(!prevent_retrogen(&mut tags, 5141).unwrap());
        let err = transition(&mut tags, 5141, "minecraft:full", false).unwrap_err();
        assert!(err.is::<PendingGeneration>());
        assert_eq!(tags, before);
    }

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
