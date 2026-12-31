//! Search only the identifiers accepted by the query parser. Cache the
//! normalised keys once, and keep the translated captions out of queries.
use super::{Hit, Target, normalized, tr};
use mca_selector::query::{block_choices, entity_choices, structure_choices};
use std::sync::LazyLock;

struct Choice {
    id: &'static str,
    key: String,
    title: Option<&'static str>,
    states: &'static [u16],
    detail: Option<String>,
}

impl Choice {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            key: normalized(id),
            title: None,
            states: &[],
            detail: None,
        }
    }
}

static BLOCKS: LazyLock<Vec<Choice>> = LazyLock::new(|| {
    block_choices()
        .map(|(id, states)| {
            let detail = match states {
                [] => None,
                [one] => Some(format!("1.12  ·  #{}:{}", one >> 4, one & 15)),
                many => {
                    let mut ids: Vec<_> = many.iter().map(|state| state >> 4).collect();
                    ids.sort_unstable();
                    ids.dedup();
                    let names = ids
                        .iter()
                        .map(|id| format!("#{id}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    Some(format!("1.12  ·  {names}"))
                }
            };
            Choice {
                states,
                detail,
                ..Choice::new(id)
            }
        })
        .collect()
});

static ENTITIES: LazyLock<Vec<Choice>> = LazyLock::new(|| {
    let mut entries: Vec<_> = entity_choices().map(Choice::new).collect();
    entries.sort_unstable_by_key(|e| e.id);
    entries
});

static STRUCTURES: LazyLock<Vec<Choice>> = LazyLock::new(|| {
    let mut entries: Vec<_> = structure_choices()
        .map(|(id, title)| Choice {
            title,
            ..Choice::new(id)
        })
        .collect();
    entries.sort_unstable_by_key(|e| e.id);
    entries
});

pub(super) fn block_detail(hit: Hit) -> Option<&'static str> {
    BLOCKS[hit.index].detail.as_deref()
}

// A metadata lookup finds a name, never a raw state constraint. Prefer
// single-state matches to umbrella names covering multiple variants.
fn numeric(text: &str) -> Option<(u16, Option<u16>)> {
    let input = text.strip_prefix('#').unwrap_or(text);
    let (id, meta) = match input.split_once(':') {
        Some((id, meta)) => (id, Some(meta.parse().ok()?)),
        None => (input, None),
    };
    Some((id.parse().ok()?, meta))
}

pub(super) fn hits(target: Target, text: &str) -> Vec<Hit> {
    let entries = match target {
        Target::FilterBlock => &*BLOCKS,
        Target::FilterEntity => &*ENTITIES,
        Target::FilterStructure => &*STRUCTURES,
        _ => unreachable!("not a name catalog"),
    };
    let text = text.trim();
    let key = normalized(text);
    let needle = key.strip_prefix("minecraft:").unwrap_or(&key);
    let number = numeric(text);
    let raw = text
        .split_once(':')
        .filter(|(ns, _)| ns.eq_ignore_ascii_case("minecraft"))
        .map_or(text, |(_, path)| path);
    let mut hits = Vec::new();
    let mut best = None;
    for (index, entry) in entries.iter().enumerate() {
        let label = entry.title.map(tr).unwrap_or(entry.id);
        let rank = if let Some((id, meta)) = number {
            if !entry
                .states
                .iter()
                .any(|state| state >> 4 == id && meta.is_none_or(|v| v == state & 15))
            {
                continue;
            }
            entry.states.len()
        } else if needle.is_empty() {
            usize::MAX
        } else if raw.eq_ignore_ascii_case(entry.id) {
            0
        } else if entry.key == needle {
            1
        } else if entry.key.contains(needle) {
            3
        } else if entry.title.is_some() {
            let title = normalized(label);
            if !title.contains(needle) {
                continue;
            }
            if title == needle { 2 } else { 3 }
        } else {
            continue;
        };
        if best.is_none_or(|(score, _)| rank < score) {
            best = Some((rank, hits.len()));
        }
        hits.push(Hit {
            index,
            id: entry.id,
            label,
            active: false,
        });
    }
    if let Some((_, pos)) = best {
        hits[..=pos].rotate_right(1);
    }
    hits
}

impl Target {
    // A bare quoted ID is literal. Quoted 'stone' and minecraft:stone
    // are distinct, but 'minecraft:stone' and stone address the same block.
    pub(super) fn existing(self, value: &str) -> Option<&str> {
        let value = value.trim();
        let literal = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\''));
        let path = literal.unwrap_or(value);
        if matches!(self, Self::FilterStructure | Self::ChangeStructure) {
            // Registered old spellings like Village have lowercase identities.
            return Some(mca_selector::structures::canonical_id(path));
        }
        path.strip_prefix("minecraft:").or_else(|| {
            (literal.is_none()
                || matches!(
                    self,
                    Self::BlockDestination | Self::OverlayBlock | Self::OverlayAdd
                ))
            .then_some(path)
        })
    }

    pub(in super::super) fn replacement(
        self,
        value: &str,
        name: &str,
        append: bool,
    ) -> Option<(std::ops::Range<usize>, String)> {
        let last = value.rsplit(',').next().unwrap_or_default();
        let end = value.len();
        if self == Self::OverlayBlock {
            // The overlay parser accepts quotes around vanilla names. Keep
            // the user's spelling of the namespace and surrounding spaces.
            let item = last.trim();
            let raw = item
                .strip_prefix('\'')
                .and_then(|v| v.strip_suffix('\''))
                .unwrap_or(item);
            let path = raw.strip_prefix("minecraft:").unwrap_or(raw);
            let span = value.substr_range(path).expect("last block is a substring");
            return Some((span.into(), name.into()));
        }
        if append && !last.trim().is_empty() {
            if value
                .split(',')
                .any(|item| self.existing(item) == Some(name))
            {
                return None;
            }
            Some((end..end, format!(",{name}")))
        } else {
            let item = last.trim_start();
            let prefix = if item.starts_with("minecraft:") {
                "minecraft:"
            } else {
                ""
            };
            Some((end - item.len()..end, format!("{prefix}{name}")))
        }
    }

    pub(in super::super) fn replace(self, value: &mut String, name: &str, append: bool) {
        if let Some((range, text)) = self.replacement(value, name, append) {
            value.replace_range(range, &text);
        }
    }
}
