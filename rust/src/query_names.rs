//! A misspelling under NOT, != or !contains can select the entire world.
//! Resolve identifiers before evaluating any chunk, in positive clauses too.
//! A quoted literal opts out of registry lookup for modded or future saves.
use super::{FilterRange, short, syntax};
use anyhow::{Result, ensure};
use std::{collections::HashSet, fmt, sync::LazyLock};

static ENTITIES: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/entities.json")).expect("embedded entity registry")
});

/// Vanilla palette filters accept the union of named blocks and older
/// aliases. Each packed legacy state stores the ID above four metadata bits.
pub fn block_choices() -> impl Iterator<Item = (&'static str, &'static [u16])> {
    let mut names: Vec<_> = crate::heights::block_names()
        // The old Java table also has a misspelled alias with a colon.
        // Only a bare path can safely take the default namespace.
        .chain(crate::legacy::block_names().filter(|id| !id.contains(':')))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .map(|name| (name, crate::legacy::variants(name)))
}

pub fn entity_choices() -> impl Iterator<Item = &'static str> {
    ENTITIES.iter().copied()
}

/// The translated group label is a search aid only. A group like Village
/// can contain several distinct identities which must remain selectable.
pub fn structure_choices() -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
    crate::structures::filter_names().map(|name| {
        let label = crate::structures::HiddenGroups::default()
            .entries()
            .find_map(|(id, label, _)| (name == id).then_some(label));
        (name, label)
    })
}

#[derive(Debug)]
pub struct UnknownFilterName {
    field: String,
    name: String,
}

impl UnknownFilterName {
    pub fn is_status(&self) -> bool {
        self.field == "status"
    }
}

impl fmt::Display for UnknownFilterName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Unknown filter {} {:?}. Check the spelling or use single quotes for a literal name.",
            self.field, self.name
        )
    }
}

impl std::error::Error for UnknownFilterName {}

fn custom(name: &str) -> bool {
    fn allowed(c: u8) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
    }
    name.split_once(':').is_some_and(|(namespace, path)| {
        !namespace.is_empty()
            && !namespace.eq_ignore_ascii_case("minecraft")
            && namespace.bytes().all(allowed)
            && !path.is_empty()
            && path.bytes().all(|c| allowed(c) || c == b'/')
    })
}

fn known(field: &str, name: &str) -> bool {
    if name.contains(':') && !name.starts_with("minecraft:") {
        return custom(name);
    }
    let path = short(name);
    if path.contains(':') {
        return false;
    }
    match field {
        "status" => syntax::STATUS_NAMES.contains(&path),
        "palette" => {
            let id = if name.starts_with("minecraft:") {
                std::borrow::Cow::Borrowed(name)
            } else {
                std::borrow::Cow::Owned(format!("minecraft:{name}"))
            };
            crate::heights::known_block(&id) || !crate::legacy::variants(path).is_empty()
        }
        // A namespaced numeric path is a data pack name, not an ID. Leave
        // that distinction to the biome filter, which needs the prefix.
        "biome" => path.parse::<i32>().is_ok() || crate::changes::known_biome(path),
        "entities" => ENTITIES.contains(path),
        "structures" | "structurestarts" => crate::structures::known_structure(name),
        _ => unreachable!("not an identifier filter"),
    }
}

pub(super) fn parse<'a>(field: &str, item: &'a str) -> Result<&'a str> {
    let item = item.trim();
    let literal = item
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .filter(|s| !s.trim().is_empty());
    let name = literal.unwrap_or(item);
    // Quoting skips the registry, but a bare decimal is still a biome ID.
    // An overflowing ID must not become a never-matching palette literal.
    if field == "biome" {
        let digits = name.strip_prefix(['-', '+']).unwrap_or(name);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            ensure!(
                name.parse::<i32>().is_ok(),
                FilterRange {
                    min: i32::MIN,
                    max: i32::MAX,
                }
            );
            return Ok(name);
        }
    }
    ensure!(
        literal.is_some() || known(field, name),
        UnknownFilterName {
            field: field.to_owned(),
            name: name.to_owned()
        }
    );
    Ok(name)
}

/// Only unquoted registry names get the default Minecraft namespace.
/// Numeric biomes are IDs even when quoted. A name like minecraft:3
/// is a literal path, distinct from numeric ID 3.
pub(super) fn saved_id(field: &str, item: &str) -> Result<String> {
    let item = item.trim();
    let name = parse(field, item)?;
    ensure!(!short(name).is_empty(), "empty name");
    if item.starts_with('\'')
        || name.contains(':')
        || (field == "biome" && name.parse::<i32>().is_ok())
    {
        Ok(name.to_owned())
    } else {
        Ok(format!("minecraft:{name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;

    #[test]
    fn misspelled_or_unbalanced_names_stop_the_entire_query() {
        for (field, good, bad) in [
            ("Palette", "stone", "minecraft:stoen"),
            ("Palette", "stone", "minecraft:minecraft:stone"),
            ("Palette", "clay", "'stone"),
            ("Palette", "clay", "stone)"),
            ("Entities", "pig", "piig"),
            ("Structures", "mineshaft", "mineshaft)"),
            ("StructureStarts", "village", "vilage"),
            ("Biome", "plains", "plians"),
            ("Biome", "plains", "&&"),
            ("Status", "full", "mod:full)"),
            ("Status", "full", "' '"),
        ] {
            for source in [
                format!(r#"{field} !contains "{bad}""#),
                format!(r#"!(xPos = 1 OR {field} intersects "{good},{bad}")"#),
                format!(r#"{field} != "{bad}""#),
            ] {
                let error = Query::parse(&source).err().expect(&source);
                assert!(error.is::<UnknownFilterName>(), "{source}: {error}");
            }
        }
    }

    #[test]
    fn biome_filter_overflow_stops_the_entire_query() {
        for id in [
            "2147483648",
            "+2147483648",
            "-2147483649",
            "9999999999999999999999",
        ] {
            for source in [
                format!("Biome != {id}"),
                format!(r#"Biome !contains "'{id}'""#),
                format!(r#"xPos = 0 OR Biome intersects "plains,'{id}'""#),
            ] {
                let error = Query::parse(&source).err().expect(&source);
                assert!(error.is::<FilterRange>(), "{source}: {error}");
            }
        }
    }

    #[test]
    fn registered_names_and_explicit_extensions_are_accepted() -> Result<()> {
        for source in [
            r#"Palette contains "stone, minecraft:stone,mod:rock,'ore'""#,
            r#"Biome intersects "ice_caves,minecraft:3,3,-1,swampland,mod:blue/lake""#,
            r#"Entities !contains "pig,minecraft:pig,'Pig',mod:flying_pig""#,
            r#"StructureStarts contains "Village,mineshaft,'custom site'""#,
            r#"Structures !contains "mod:group/site,'minecraft:custom'""#,
        ] {
            Query::parse(source)?;
        }
        for &name in ENTITIES.iter() {
            assert!(known("entities", name));
            assert!(known("entities", &format!("minecraft:{name}")));
        }
        Ok(())
    }
}
