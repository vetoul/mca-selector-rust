//! Index just the identities of live entities during paste planning. The
//! writer will read the original bytes again. Inventory items, attributes,
//! spawner templates and mob links are not themselves copied entities.
use super::Walk;
use crate::sections::Sections;
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Tag;
use uuid::Uuid;

// A paste may move one vehicle and duplicate another in the same chunk.
// Both sets must have unique IDs, but only copies need fresh UUIDs.
#[derive(Default)]
pub(crate) struct ActorIds {
    pub copied: Vec<Uuid>,
    pub moved: Vec<Uuid>,
}

pub(crate) enum ActorScope<'a> {
    Copy,
    Move,
    Sections {
        source: &'a Sections,
        incoming: Option<&'a Sections>,
    },
}

impl ActorIds {
    /// Return whether there are actors in this record, including actors without
    /// their own UUID which may still refer to a copied mob in another chunk.
    pub(crate) fn collect(
        &mut self,
        bytes: &[u8],
        terrain: bool,
        scope: &ActorScope<'_>,
    ) -> Result<bool> {
        let (mut input, _) = Walk::new(bytes)?;
        let found = self.body(&mut input, terrain, false, scope)?;
        ensure!(input.bytes.is_empty(), "unexpected data following NBT root");
        Ok(found)
    }

    fn body(
        &mut self,
        input: &mut Walk<'_>,
        terrain: bool,
        level: bool,
        scope: &ActorScope<'_>,
    ) -> Result<bool> {
        let mut actors = None;
        loop {
            let tag = input.tag()?;
            if tag == Tag::End {
                return Ok(actors.unwrap_or(false));
            }
            let name = input.string()?;
            match name {
                b"Level" if !level => {
                    ensure!(
                        terrain && tag == Tag::Compound,
                        "unexpected Level in entity record"
                    );
                    ensure!(actors.is_none(), "ambiguous entity containers");
                    actors = Some(self.body(input, terrain, true, scope)?);
                }
                b"Entities" | b"entities" => {
                    ensure!(actors.is_none(), "ambiguous entity lists");
                    // A 1.16 spawn placeholder is valid only at Level.Entities.
                    if level && name == b"Entities" && tag == Tag::LongArray {
                        ensure!(input.len()? == 0, "nonempty entity placeholder");
                        actors = Some(false);
                        continue;
                    }
                    ensure!(tag == Tag::List, "expected an entity list");
                    let count = compound_count(input)?;
                    actors = Some(count > 0);
                    input.check_strings = true;
                    for _ in 0..count {
                        let moves = match scope {
                            ActorScope::Copy => false,
                            ActorScope::Move => true,
                            ActorScope::Sections { source, incoming } => {
                                let start = input.bytes;
                                let y = vehicle_section(input)?;
                                if !source.contains(y) {
                                    continue;
                                }
                                input.bytes = start;
                                incoming.is_some_and(|slice| {
                                    slice.contains(y.saturating_sub(slice.shift))
                                })
                            }
                        };
                        actor(
                            input,
                            if moves {
                                &mut self.moved
                            } else {
                                &mut self.copied
                            },
                            0,
                        )?;
                    }
                    input.check_strings = false;
                }
                _ => input.skip_value(tag)?,
            }
        }
    }
}

fn compound_count(input: &mut Walk<'_>) -> Result<usize> {
    let item = input.tag()?;
    let count = input.len()?;
    ensure!(
        count == 0 || item == Tag::Compound,
        "expected compounds in the entity list"
    );
    Ok(count)
}

// Only partial pastes need a height. Pos may follow the entire passenger
// tree, and invalid UUIDs outside the requested slice must not enter the
// index. Consume the whole vehicle to detect duplicate positions.
fn vehicle_section(input: &mut Walk<'_>) -> Result<i32> {
    let mut section = None;
    loop {
        let tag = input.tag()?;
        if tag == Tag::End {
            break;
        }
        if input.string()? != b"Pos" {
            input.skip_value(tag)?;
            continue;
        }
        ensure!(section.is_none(), "duplicate entity Pos");
        ensure!(tag == Tag::List, "missing entity position");
        let kind = input.tag()?;
        let count = input.len()?;
        ensure!(count >= 2, "missing entity height");
        input.skip_value(kind)?;
        let y = match kind {
            Tag::Byte => i8::from_be_bytes(input.take()?) as f64,
            Tag::Short => i16::from_be_bytes(input.take()?) as f64,
            Tag::Int => i32::from_be_bytes(input.take()?) as f64,
            Tag::Long => i64::from_be_bytes(input.take()?) as f64,
            Tag::Float => f32::from_be_bytes(input.take()?) as f64,
            Tag::Double => f64::from_be_bytes(input.take()?),
            _ => bail!("missing entity height"),
        };
        section = Some(crate::sections::entity_section(y)?);
        input.skip_values(kind, count - 2)?;
    }
    section.context("missing entity position")
}

fn actor(input: &mut Walk<'_>, ids: &mut Vec<Uuid>, depth: usize) -> Result<()> {
    ensure!(
        depth < crate::relocate::MAX_ACTOR_DEPTH,
        "passenger nesting too deep"
    );
    let (mut uuid, mut high, mut low) = (None, None, None);
    let (mut passengers, mut riding, mut position) = (false, false, false);
    loop {
        let tag = input.tag()?;
        if tag == Tag::End {
            break;
        }
        let name = input.string()?;
        match name {
            b"UUID" => {
                ensure!(uuid.is_none(), "duplicate entity UUID field");
                uuid = Some(match tag {
                    Tag::IntArray if input.len()? == 4 => Uuid::from_bytes(input.take()?),
                    Tag::String => {
                        Uuid::try_parse_ascii(input.string()?).context("Malformed entity UUID")?
                    }
                    _ => bail!("Malformed entity UUID"),
                });
            }
            b"UUIDMost" | b"UUIDLeast" => {
                let part = if name == b"UUIDMost" {
                    &mut high
                } else {
                    &mut low
                };
                ensure!(part.is_none(), "duplicate legacy entity UUID field");
                ensure!(tag == Tag::Long, "Incomplete legacy entity UUID");
                *part = Some(u64::from_be_bytes(input.take()?));
            }
            b"Passengers" => {
                ensure!(
                    !passengers && tag == Tag::List,
                    "invalid or duplicate Passengers"
                );
                passengers = true;
                for _ in 0..compound_count(input)? {
                    actor(input, ids, depth + 1)?;
                }
            }
            b"Riding" => {
                ensure!(
                    !riding && tag == Tag::Compound,
                    "invalid or duplicate Riding"
                );
                riding = true;
                actor(input, ids, depth + 1)?;
            }
            _ => {
                if name == b"Pos" {
                    ensure!(!position, "duplicate entity Pos");
                    position = true;
                }
                input.skip_values_at(tag, 1, 2 * depth + 2)?;
            }
        }
    }
    if high.is_some() || low.is_some() {
        let (hi, lo) = high.zip(low).context("Incomplete legacy entity UUID")?;
        let legacy = Uuid::from_u64_pair(hi, lo);
        ensure!(
            uuid.is_none_or(|id| id == legacy),
            "Conflicting entity UUID fields"
        );
        uuid = Some(legacy);
    }
    if let Some(id) = uuid {
        ids.push(id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::{LongArray, Value, nbt};

    #[test]
    fn only_live_actor_ids_are_indexed_in_each_layout() -> Result<()> {
        let mob = nbt!({
            "UUID":[I;-1,-1,0,9],"UUIDMost":-1i64,"UUIDLeast":9i64,
            "Passengers":[{"UUID":"00000000-0000-0000-0000-000000000002"}],
            "Riding":{"UUIDMost":0i64,"UUIDLeast":3i64},
            "Inventory":[{"UUID":"opaque"}],"mod:data":{"Passengers":[{"UUID":[I;0,0,0,4]}]}
        });
        let mut expected = [
            Uuid::from_u64_pair(u64::MAX, 9),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
        ];
        expected.sort_unstable();
        for doc in [
            nbt!({"Level":{"Entities":[mob.clone()]}}),
            nbt!({"entities":[mob.clone()]}),
            nbt!({"Entities":[mob]}),
        ] {
            let raw = fastnbt::to_bytes(&doc)?;
            let mut ids = ActorIds::default();
            assert!(ids.collect(&raw, true, &ActorScope::Copy)?);
            assert!(ids.collect(&raw, true, &ActorScope::Move)?);
            ids.copied.sort_unstable();
            ids.moved.sort_unstable();
            assert_eq!(ids.copied, expected);
            assert_eq!(ids.moved, expected);
            for end in 0..raw.len() {
                assert!(
                    ActorIds::default()
                        .collect(&raw[..end], true, &ActorScope::Copy)
                        .is_err(),
                    "{end}"
                );
            }
        }
        let empty = LongArray::new(vec![]);
        let raw = fastnbt::to_bytes(&nbt!({"Level":{"Entities":empty}}))?;
        assert!(!ActorIds::default().collect(&raw, true, &ActorScope::Copy)?);
        Ok(())
    }

    #[test]
    fn vehicle_height_selects_its_entire_tree_in_each_numeric_encoding() -> Result<()> {
        let source = Sections::parse("-2:-1", 0)?;
        let incoming = Sections::parse("-2", 1)?;
        let scope = ActorScope::Sections {
            source: &source,
            incoming: Some(&incoming),
        };
        for y in [
            nbt!([0i8, -17i8, 0i8]),
            nbt!([0i16, -17i16, 0i16]),
            nbt!([0, -17, 0]),
            nbt!([0i64, -17i64, 0i64]),
            nbt!([0f32, -16.01f32, 0f32]),
            nbt!([0., -16.01, 0.]),
        ] {
            let root = nbt!({"Entities":[
                {"UUID":[I;0,0,0,1],"Pos":y,"Passengers":[{"Pos":[0.,200.,0.],"UUID":[I;0,0,0,2]}]},
                {"Pos":[0.,-16.,0.],"UUID":[I;0,0,0,3]},
                {"Pos":[0.,0.,0.],"UUID":"not part of this paste"}
            ]});
            let mut ids = ActorIds::default();
            let raw = fastnbt::to_bytes(&root)?;
            assert!(ids.collect(&raw, false, &scope)?);
            ids.copied.sort_unstable();
            assert_eq!(ids.copied, [Uuid::from_u128(1), Uuid::from_u128(2)]);
            assert_eq!(ids.moved, [Uuid::from_u128(3)]);
        }
        for entry in [nbt!({}), nbt!({"Pos":[0.]}), nbt!({"Pos":[0.,f64::NAN,0.]})] {
            let raw = fastnbt::to_bytes(&nbt!({"Entities":[entry]}))?;
            assert!(ActorIds::default().collect(&raw, false, &scope).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_malformed_ids_and_excessive_nesting() -> Result<()> {
        for actor in [
            nbt!({"UUID":[I;1,2]}),
            nbt!({"UUID":"invalid"}),
            nbt!({"UUIDLeast":1i64}),
            nbt!({"UUID":[I;0,0,0,1],"UUIDMost":0i64,"UUIDLeast":2i64}),
            nbt!({"UUIDMost":1,"UUIDLeast":2i64}),
            nbt!({"Passengers":[1]}),
            nbt!({"Riding":[]}),
        ] {
            let raw = fastnbt::to_bytes(&nbt!({"Entities":[actor]}))?;
            assert!(
                ActorIds::default()
                    .collect(&raw, false, &ActorScope::Copy)
                    .is_err()
            );
        }
        let mut nested = nbt!({"UUID":[I;0,0,0,1]});
        for _ in 1..crate::relocate::MAX_ACTOR_DEPTH {
            nested = nbt!({"Passengers":[nested]});
        }
        let doc = |entry: Value| fastnbt::to_bytes(&nbt!({"Entities":[entry]}));
        let raw = doc(nested.clone())?;
        let mut ids = ActorIds::default();
        assert!(ids.collect(&raw, false, &ActorScope::Copy)?);
        assert_eq!(ids.copied, [Uuid::from_u128(1)]);
        let raw = doc(nbt!({"Riding":nested}))?;
        assert!(ids.collect(&raw, false, &ActorScope::Copy).is_err());
        Ok(())
    }
}
