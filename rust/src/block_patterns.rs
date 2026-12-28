//! Resolve patterns against the original named palettes. Numeric IDs, implicit
//! air and targets created during this edit never participate in the search.
use super::{Destination, Replacements, States, Target, control_ticks, name};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use regex::bytes::{RegexSet, RegexSetBuilder};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

// Try literal IDs first, including mod namespaces and paths containing dots.
// Match Java's explicit minecraft: prefix or single-quoted custom source.
pub(super) fn source(text: &str) -> Option<&str> {
    let pattern = if text.starts_with("minecraft:") {
        text
    } else {
        text.strip_prefix('\'')?.strip_suffix('\'')?
    };
    (pattern.is_ascii()
        && !pattern.contains(['\'', '"'])
        && pattern.bytes().any(|b| b"*+?|()[]{}^$\\".contains(&b)))
    .then_some(pattern)
}

pub(super) struct Patterns {
    matcher: RegexSet,
    targets: Vec<Arc<Destination>>,
}

impl Patterns {
    pub(super) fn compile(rules: Vec<(&str, Arc<Destination>)>) -> Result<Option<Box<Self>>> {
        if rules.is_empty() {
            return Ok(None);
        }
        let mut seen = HashSet::new();
        let mut expressions = Vec::with_capacity(rules.len());
        let mut targets = Vec::with_capacity(rules.len());
        for (pattern, target) in rules {
            ensure!(
                seen.insert(pattern),
                "duplicate replacement pattern {pattern}"
            );
            expressions.push(format!(r"\A(?:{pattern})\z"));
            targets.push(target);
        }

        // Validate the standalone expressions before adding the outer group.
        // Otherwise an unbalanced expression like a)|(?:b could break out of
        // the anchors and turn a whole-ID match into a partial one.
        let build = |input: Vec<&str>| {
            RegexSetBuilder::new(input)
                .unicode(false)
                .size_limit(2 << 20)
                .dfa_size_limit(1 << 20)
                .nest_limit(64)
                .build()
                .context("invalid or oversized ReplaceBlocks pattern")
        };
        build(seen.into_iter().collect())?;
        let matcher = build(expressions.iter().map(String::as_str).collect())?;
        Ok(Some(Box::new(Self { matcher, targets })))
    }

    fn get(&self, block: &str) -> Result<Option<Arc<Target>>> {
        let hits = self.matcher.matches(block.as_bytes());
        let mut matches = hits.iter();
        let Some(index) = matches.next() else {
            return Ok(None);
        };
        ensure!(
            matches.next().is_none(),
            "multiple replacement patterns match {block}"
        );
        Target::resolve(block, self.targets[index].clone())
            .with_context(|| format!("invalid replacement for {block}"))
            .map(Some)
    }
}

// Each distinct source needs its own resolved rule for compatibility checks
// and door pairing. Bound the lifetime of world-supplied names to one chunk.
pub(super) struct ChunkRules<'a> {
    pub(super) base: &'a Replacements,
    matched: Option<HashMap<String, Arc<Target>>>,
    pub(super) changes_controls: bool,
    pub(super) changes_doors: bool,
    pub(super) check_water_ticks: bool,
}

impl<'a> ChunkRules<'a> {
    pub(super) fn resolve(base: &'a Replacements, sections: Option<&Value>) -> Result<Self> {
        let mut rules = Self {
            base,
            matched: None,
            changes_controls: base.changes_controls,
            changes_doors: base.changes_doors,
            check_water_ticks: base.check_water_ticks,
        };
        let (Some(patterns), Some(Value::List(sections))) = (&base.patterns, sections) else {
            return Ok(rules);
        };

        let mut seen = HashSet::new();
        for section in sections {
            let Value::Compound(tags) = section else {
                continue;
            };
            if tags.contains_key("Blocks") {
                continue;
            }
            let Some(states) = States::read(tags)? else {
                continue;
            };
            for entry in states.palette {
                let block = name(entry).context("missing block ID")?;
                if !seen.insert(block) || base.named.contains_key(block) {
                    continue;
                }
                if let Some(target) = patterns.get(block)? {
                    rules.changes_controls |= control_ticks::needs_index(block, &target);
                    rules.check_water_ticks |= control_ticks::carries_water(&target);
                    rules.changes_doors |= target.edit.door().is_some();
                    rules
                        .matched
                        .get_or_insert_with(HashMap::new)
                        .insert(block.to_owned(), target);
                }
            }
        }
        Ok(rules)
    }

    pub(super) fn get(&self, block: &str) -> Option<&Arc<Target>> {
        self.base
            .named
            .get(block)
            .or_else(|| self.matched.as_ref()?.get(block))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Records, Tags, get};
    use super::*;
    use fastnbt::{ByteArray, nbt};

    fn replace(rules: &str, body: &mut Tags) -> Result<bool> {
        Replacements::parse(rules)?.replace(
            body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None,
        )
    }

    #[test]
    fn sources_are_anchored_and_literals_keep_their_meaning() -> Result<()> {
        let rules = Replacements::parse(
            r"'minecraft:red_wool|test\.mod:lamp_[0-9]{1,2}'=stone,test.mod:lamp_2=dirt",
        )?;
        assert!(!rules.is_identity());
        let sections = nbt!([{"Y":0i8,"block_states":{"palette":["minecraft:red_wool"]}},
            {"Y":1i8,"block_states":{"palette":["test.mod:lamp_2"]}},
            {"Y":2i8,"block_states":{"palette":["test.mod:lamp_20"]}}]);
        let resolved = ChunkRules::resolve(&rules, Some(&sections))?;
        let red = resolved.get("minecraft:red_wool").unwrap();
        let lamp = resolved.get("test.mod:lamp_20").unwrap();
        assert_eq!(red.state.name, "minecraft:stone");
        assert_eq!(
            resolved.get("test.mod:lamp_2").unwrap().state.name,
            "minecraft:dirt"
        );
        assert!(Arc::ptr_eq(&red.state, &lamp.state));
        assert!(!Arc::ptr_eq(red, lamp));

        let matcher = rules.patterns.as_ref().unwrap();
        for id in [
            "minecraft:red_wool_slab",
            "x:test.mod:lamp_20",
            "testXmod:lamp_20",
            "test.mod:lamp_200",
        ] {
            assert!(matcher.get(id)?.is_none(), "{id}");
        }
        assert!(
            Replacements::parse("'test.mod:foo.bar'=stone")?
                .patterns
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn reject_bad_or_excessive_patterns_before_editing() {
        for clause in [
            ".*=stone",
            "red|blue=stone",
            "mod:.*=stone",
            "minecraft:bad id=dirt",
            "minecraft:(a=dirt",
            "minecraft:a)|(?:b=dirt",
            r"'(a)\1'=stone",
            "minecraft:(?!stone).*_slab=dirt",
            "minecraft:(ab){99999999}=stone",
            "minecraft:.*=stone,'minecraft:.*'=dirt",
            "stone=minecraft:.*",
        ] {
            assert!(Replacements::parse(clause).is_err(), "{clause}");
        }
    }

    #[test]
    fn ambiguous_pattern_failure_precedes_any_section_edit() {
        let Value::Compound(mut body) = nbt!({"sections":[
            {"Y":0i8,"block_states":{"palette":["minecraft:stone"]}},
            {"Y":1i8,"block_states":{"palette":["minecraft:red_wool"]}}
        ]}) else {
            unreachable!()
        };
        let before = body.clone();
        let error = replace(
            "stone=dirt,minecraft:.*_wool=air,minecraft:red_.*=glass",
            &mut body,
        )
        .unwrap_err();
        assert!(error.to_string().contains("minecraft:red_wool"));
        assert_eq!(before, body);
    }

    #[test]
    fn only_original_named_sources_are_used() -> Result<()> {
        let Value::Compound(mut body) = nbt!({"sections":[
            {"Y":0i8,"block_states":{"palette":["minecraft:red_wool"]}},
            {"Y":1i8,"block_states":{"palette":[{"Name":"minecraft:blue_wool"}]}},
            {"Y":2i8,"block_states":{"palette":[{"id":"minecraft:black_wool"}]}},
            {"Y":3i8,"block_states":{"palette":["minecraft:white_wool"]}}
        ]}) else {
            unreachable!()
        };
        let edit =
            "minecraft:(red|blue|black)_wool=white_wool,white_wool=stone,blue_wool=diamond_block";
        assert!(replace(edit, &mut body)?);
        let Value::List(sections) = &body["sections"] else {
            unreachable!()
        };
        for (section, expected) in
            sections
                .iter()
                .zip(["white_wool", "diamond_block", "white_wool", "stone"])
        {
            let Value::Compound(tags) = section else {
                unreachable!()
            };
            let states = States::read(tags)?.unwrap();
            assert_eq!(
                name(&states.palette[0]).unwrap(),
                format!("minecraft:{expected}")
            );
        }
        Ok(())
    }

    #[test]
    fn numeric_sections_use_only_literal_rules() -> Result<()> {
        let Value::Compound(mut body) = nbt!({"Sections":[{"Y":0i8,
            "Blocks":ByteArray::new(vec![1;4096]),"Data":ByteArray::new(vec![0;2048])
        }]}) else {
            unreachable!()
        };
        let old = body.clone();
        assert!(!replace("minecraft:.*=gold_block", &mut body)?);
        assert_eq!(body, old);
        assert!(replace("minecraft:.*=gold_block,stone=dirt", &mut body)?);
        let Value::List(sections) = &body["Sections"] else {
            unreachable!()
        };
        assert_eq!(
            get(&sections[0], "Blocks"),
            Some(&Value::ByteArray(ByteArray::new(vec![3; 4096])))
        );
        Ok(())
    }

    #[test]
    fn matched_rules_retain_placement_and_pending_updates() -> Result<()> {
        let Value::Compound(mut body) = nbt!({
            "sections":[
                {"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:oak_button",
                    "Properties":{"face":"wall","facing":"east","powered":"true"}}]}},
                {"Y":1i8,"block_states":{"palette":[{"Name":"minecraft:lantern",
                    "Properties":{"hanging":"true","waterlogged":"true"}}]}}
            ],
            "block_ticks":[{"i":"minecraft:oak_button","x":0,"y":0,"z":0,"t":2}],
            "fluid_ticks":[{"i":"minecraft:water","x":0,"y":16,"z":0,"t":5}]
        }) else {
            unreachable!()
        };
        let mut literal = body.clone();
        assert!(replace(
            "oak_button=stone_button,lantern=soul_lantern",
            &mut literal
        )?);
        assert!(replace(
            "minecraft:.*_button=stone_button,minecraft:l[a-z]+=soul_lantern",
            &mut body
        )?);
        assert_eq!(body, literal);
        assert_eq!(
            body["block_ticks"],
            nbt!([{"i":"minecraft:stone_button","x":0,"y":0,"z":0,"t":2}])
        );
        assert_eq!(
            body["fluid_ticks"],
            nbt!([{"i":"minecraft:water","x":0,"y":16,"z":0,"t":5}])
        );
        Ok(())
    }

    #[test]
    fn matched_partial_door_edits_still_require_pairs() {
        let Value::Compound(mut body) = nbt!({"sections":[
            {"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:oak_door","Properties":{"half":"lower"}}]}}
        ]}) else {
            unreachable!()
        };
        let before = body.clone();
        let error = replace(
            "minecraft:.*_door={Name:birch_door,Properties:{open:'true'}}",
            &mut body,
        )
        .unwrap_err();
        assert!(error.to_string().contains("upper"), "{error}");
        assert_eq!(body, before);
    }
}
