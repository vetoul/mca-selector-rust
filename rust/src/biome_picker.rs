//! Look up biome names without changing a version-checked edit into a raw
//! numeric write. The same catalog supplies both editors and every locale.
use super::{Hit, normalized};
use mca_selector::changes::{BiomeMapping, biome_choices};
use std::sync::LazyLock;

struct Biome {
    name: &'static str,
    key: String,
    id: Option<i32>,
    older: bool,
    detail: String,
}

static BIOMES: LazyLock<Vec<Biome>> = LazyLock::new(|| {
    let mut entries: Vec<_> = biome_choices()
        .map(|(name, mapping)| {
            let (id, older, detail) = match mapping {
                BiomeMapping::Id { id, current } if current != name => {
                    (Some(id), true, format!("#{id} → {current}"))
                }
                BiomeMapping::Id { id, .. } => (Some(id), false, format!("ID {id}")),
                BiomeMapping::Palette { since } => (None, false, format!("DataVersion ≥ {since}")),
            };
            Biome {
                name,
                key: normalized(name),
                id,
                older,
                detail,
            }
        })
        .collect();
    entries.sort_unstable_by_key(|b| (b.older, b.name));
    entries
});

pub(super) fn detail(hit: Hit) -> &'static str {
    &BIOMES[hit.index].detail
}

pub(super) fn hits(text: &str) -> Vec<Hit> {
    let text = text.trim();
    let id = text.strip_prefix('#').unwrap_or(text).parse::<i32>().ok();
    let query = normalized(text);
    let needle = query.strip_prefix("minecraft:").unwrap_or(&query);
    let mut hits = Vec::new();
    let mut exact = None;
    for (index, biome) in BIOMES.iter().enumerate() {
        if id.is_some() {
            if biome.id != id {
                continue;
            }
        } else if !biome.key.contains(needle) {
            continue;
        } else if biome.key == needle {
            exact = Some(hits.len());
        }
        hits.push(Hit {
            index,
            id: biome.name,
            label: biome.name,
            active: false,
        });
    }
    if let Some(index) = exact {
        hits[..=index].rotate_right(1);
    }
    hits
}

// Bare quoted names in a filter are literal, without the default
// namespace. They must not be mistaken for a vanilla list entry.
pub(in super::super) fn short(value: &str) -> &str {
    let name = value.trim();
    name.strip_prefix("minecraft:").unwrap_or(name)
}

pub(in super::super) fn replace(value: &mut String, name: &str, append: bool) {
    let last = value.rsplit(',').next().unwrap_or_default();
    if append && !last.trim().is_empty() {
        if !value.split(',').any(|item| short(item) == name) {
            value.push(',');
            value.push_str(name);
        }
    } else {
        let item = last.trim_start();
        let qualified = item.starts_with("minecraft:");
        value.truncate(value.len() - item.len());
        if qualified {
            value.push_str("minecraft:");
        }
        value.push_str(name);
    }
}
