//! Explicit properties normally describe a replacement state. For a partial
//! edit, validate only the supplied fields and keep the other stored settings.
use super::{BlockChange, Tags, container_changes, doors, notes};
use anyhow::{Result, bail, ensure};
use fastnbt::Value;

#[derive(Clone, Copy)]
pub(super) enum PropertyEdit {
    Literal,
    Door(doors::Patch),
    Note(notes::Patch),
    Diode,
    Machine,
    Chest,
}

impl PropertyEdit {
    pub(super) fn parse(
        from: &str,
        to: &str,
        change: BlockChange,
        props: Option<&Value>,
    ) -> Result<Self> {
        let Some(Value::Compound(edits)) = props else {
            return Ok(Self::Literal);
        };
        if edits.is_empty() {
            return Ok(Self::Literal);
        }
        if let Some(patch) = doors::Patch::parse(from, to, props)? {
            return Ok(Self::Door(patch));
        }
        if let Some(patch) = notes::Patch::parse(from, to, props)? {
            return Ok(Self::Note(patch));
        }
        // Container changes are classified by the exact source and target
        // IDs. Never infer a shared layout from a modded suffix.
        if !matches!(change, BlockChange::Same | BlockChange::Container(_)) {
            return Ok(Self::Literal);
        }
        const FLAG: &[&str] = &["true", "false"];
        const HORIZONTAL: &[&str] = &["north", "south", "east", "west"];
        const ALL: &[&str] = &["down", "up", "north", "south", "east", "west"];
        const OUTLETS: &[&str] = &["down", "north", "south", "east", "west"];
        let (kind, schema): (_, &[(&str, &[&str])]) = match to {
            "minecraft:repeater" => (
                Self::Diode,
                &[
                    ("facing", HORIZONTAL),
                    ("powered", FLAG),
                    ("delay", &["1", "2", "3", "4"]),
                    ("locked", FLAG),
                ],
            ),
            "minecraft:comparator" => (
                Self::Diode,
                &[
                    ("facing", HORIZONTAL),
                    ("powered", FLAG),
                    ("mode", &["compare", "subtract"]),
                ],
            ),
            "minecraft:ender_chest" => (
                Self::Chest,
                &[("facing", HORIZONTAL), ("waterlogged", FLAG)],
            ),
            _ if container_changes::is_chest(to) => (
                Self::Chest,
                &[
                    ("facing", HORIZONTAL),
                    ("type", &["single", "left", "right"]),
                    ("waterlogged", FLAG),
                ],
            ),
            "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker" => {
                (Self::Machine, &[("facing", HORIZONTAL), ("lit", FLAG)])
            }
            "minecraft:dispenser" | "minecraft:dropper" => {
                (Self::Machine, &[("facing", ALL), ("triggered", FLAG)])
            }
            "minecraft:hopper" => (Self::Machine, &[("facing", OUTLETS), ("enabled", FLAG)]),
            "minecraft:barrel" => (Self::Machine, &[("facing", ALL), ("open", FLAG)]),
            "minecraft:brewing_stand" => (
                Self::Machine,
                &[
                    ("has_bottle_0", FLAG),
                    ("has_bottle_1", FLAG),
                    ("has_bottle_2", FLAG),
                ],
            ),
            _ => return Ok(Self::Literal),
        };
        for (key, value) in edits {
            let Some((_, choices)) = schema.iter().find(|(name, _)| key == name) else {
                bail!("unknown {to} property {key}");
            };
            ensure!(
                value.as_str().is_some_and(|s| choices.contains(&s)),
                "invalid {to} {key}, expected {}",
                choices.join(" or ")
            );
        }
        Ok(kind)
    }

    pub(super) fn merge(self, original: &mut Tags, edits: &Tags) -> Result<()> {
        if matches!(self, Self::Chest)
            && !edits.contains_key("type")
            && let Some(facing) = edits.get("facing").and_then(Value::as_str)
            && let Some(side @ ("left" | "right")) = original.get("type").and_then(Value::as_str)
        {
            // A half is left/right relative to the front. Reversing both
            // halves must keep each connected to the same neighboring block.
            let old = match original.get("facing") {
                Some(Value::String(s)) => s.as_str(),
                None => "north",
                _ => bail!("invalid double chest facing"),
            };
            if old != facing {
                ensure!(
                    matches!(
                        (old, facing),
                        ("north", "south")
                            | ("south", "north")
                            | ("east", "west")
                            | ("west", "east")
                    ),
                    "turning a double chest from {old} to {facing} would disconnect it. Set type:single to split the pair explicitly"
                );
                let reversed = if side == "left" { "right" } else { "left" };
                original.insert("type".into(), Value::String(reversed.into()));
            }
        }
        original.extend(edits.clone());
        Ok(())
    }

    pub(super) fn door(self) -> Option<doors::Patch> {
        if let Self::Door(patch) = self {
            Some(patch)
        } else {
            None
        }
    }
}

#[cfg(test)]
#[path = "chest_properties_tests.rs"]
mod chest_tests;

#[cfg(test)]
mod tests {
    use super::super::{Format, Records, Replacements, properties};
    use anyhow::Result;
    use fastnbt::{Value, nbt};

    #[test]
    fn partial_machine_edits_override_only_supplied_settings() -> Result<()> {
        for (from, to, edit, retained) in [
            (
                "furnace",
                "furnace",
                "lit:'false'",
                nbt!({"facing":"west","lit":"false"}),
            ),
            (
                "smoker",
                "blast_furnace",
                "facing:west",
                nbt!({"facing":"west","lit":"true"}),
            ),
            (
                "hopper",
                "hopper",
                "facing:down",
                nbt!({"facing":"down","enabled":"false"}),
            ),
            (
                "dropper",
                "dispenser",
                "triggered:'false'",
                nbt!({"facing":"down","triggered":"false"}),
            ),
            (
                "barrel",
                "barrel",
                "open:'false'",
                nbt!({"facing":"up","open":"false"}),
            ),
            (
                "brewing_stand",
                "brewing_stand",
                "has_bottle_2:'true'",
                nbt!({"has_bottle_0":"false","has_bottle_1":"true","has_bottle_2":"true"}),
            ),
        ] {
            let rules =
                Replacements::parse(&format!("{from}={{Name:{to},Properties:{{{edit}}}}}"))?;
            let name = format!("minecraft:{from}");
            let target = &rules.named[&name];
            let mut original = retained.clone();
            let key = edit.split_once(':').unwrap().0;
            let Value::Compound(fields) = &mut original else {
                unreachable!()
            };
            fields.remove(key);
            for (fmt, state) in [
                (
                    Format::Classic,
                    nbt!({"Name":name.clone(),"Properties":original.clone()}),
                ),
                (
                    Format::Modern,
                    nbt!({"id":name.clone(),"properties":original.clone()}),
                ),
            ] {
                let output = target.value(fmt, &state)?;
                assert_eq!(properties(&output), Some(&retained), "{from}");
            }
        }
        Ok(())
    }

    #[test]
    fn machine_edits_validate_faces_flags_and_block_families() -> Result<()> {
        for (name, prop) in [
            ("hopper", "facing:up"),
            ("furnace", "facing:down"),
            ("smoker", "lit:'1'"),
            ("blast_furnace", "lit:'FALSE'"),
            ("dispenser", "powered:'true'"),
            ("dropper", "triggered:'on'"),
            ("barrel", "open:'yes'"),
            ("brewing_stand", "has_bottle_3:'false'"),
        ] {
            let rule = format!("{name}={{Name:{name},Properties:{{{prop}}}}}");
            assert!(Replacements::parse(&rule).is_err(), "{rule}");
        }
        for (from, to) in [
            ("mod:furnace", "mod:furnace"),
            ("mod:hopper", "hopper"),
            ("dropper", "hopper"),
            ("barrel", "furnace"),
        ] {
            let rules = Replacements::parse(&format!(
                "'{from}'={{Name:'{to}',Properties:{{facing:south}}}}"
            ))?;
            let target = rules.named.values().next().unwrap();
            let old = nbt!({"Name":from,"Properties":{"facing":"east","custom":"foreign"}});
            let output = target.value(Format::Classic, &old)?;
            assert_eq!(properties(&output), Some(&nbt!({"facing":"south"})));
        }
        Ok(())
    }

    #[test]
    fn repeated_patch_preserves_unknown_tags_and_is_a_no_op() -> Result<()> {
        let rules = Replacements::parse("furnace={Name:furnace,Properties:{lit:'false'}}")?;
        let state = nbt!({"id":"minecraft:furnace","properties":{"lit":"true","facing":"east","custom":"value"},"extension":42});
        let Value::Compound(mut chunk) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[state]}}],
            "block_entities":[{"id":"minecraft:furnace","x":-1,"y":-1,"z":-1,"CookTime":12i16}]
        }) else {
            unreachable!()
        };
        let entities = chunk["block_entities"].clone();
        assert!(rules.replace(
            &mut chunk,
            5141,
            (-1, -1),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(chunk["block_entities"], entities);
        let expected = nbt!({"id":"minecraft:furnace","properties":{"lit":"false","facing":"east","custom":"value"},"extension":42});
        let Value::List(sections) = &chunk["sections"] else {
            unreachable!()
        };
        let states = super::super::get(&sections[0], "block_states").unwrap();
        assert_eq!(
            super::super::get(states, "palette"),
            Some(&nbt!([expected]))
        );
        let saved = chunk.clone();
        assert!(!rules.replace(
            &mut chunk,
            5141,
            (-1, -1),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(chunk, saved);
        Ok(())
    }
}
