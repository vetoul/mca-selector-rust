//! Relocate positions inside known entity, item and block-entity layouts.
//! Never walk arbitrary compounds looking for coordinate-like key names.
//! Nested inventories, passenger trees and spawn templates can refer to each
//! other, so every recursive descent shares the same depth limit.
use super::{
    Coord, Mapping, Offset, Tags, block_delta, chunk_delta, each, height, pair, swapped, vec3,
};
use crate::resource_id::{same_dimension, vanilla_path};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;

pub(super) const MAX_DEPTH: usize = 32;
fn nested(depth: usize) -> Result<()> {
    ensure!(depth < MAX_DEPTH, "entity or inventory nesting too deep");
    Ok(())
}

pub(super) fn child<'a>(parent: &'a mut Tags, key: &str) -> Option<&'a mut Tags> {
    match parent.get_mut(key)? {
        Value::Compound(child) => Some(child),
        _ => None,
    }
}

pub(super) fn brain_memories(tags: &mut Tags) -> Option<&mut Tags> {
    child(child(tags, "Brain")?, "memories")
}

pub(super) fn id(tags: &Tags) -> &str {
    let name = tags.get("id").and_then(Value::as_str).unwrap_or_default();
    vanilla_path(name)
}

/// A listener can retain both an in-flight vibration and a candidate
/// for the next tick. Both carry absolute positions and entity links.
pub(super) fn vibrations(
    t: &mut Tags,
    mut visit: impl FnMut(&mut Tags) -> Result<()>,
) -> Result<()> {
    if !matches!(
        id(t),
        "warden" | "allay" | "sculk_sensor" | "calibrated_sculk_sensor" | "sculk_shrieker"
    ) {
        return Ok(());
    }
    if let Some(listener) = child(t, "listener") {
        if let Some(event) = child(listener, "event") {
            visit(event)?;
        }
        if let Some(event) = child(listener, "selector").and_then(|s| child(s, "event")) {
            visit(event)?;
        }
    }
    Ok(())
}

// A swap can move a link's destination in either direction or leave it
// in place. Arithmetic shifts put blocks -1 and -16 in the same chunk.
fn axis(value: &Value) -> Option<i32> {
    let block = value.as_f64()?.floor();
    (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&block)
        .then_some((block as i32) >> 4)
}

fn target_chunk(pos: &Value) -> Option<Coord> {
    match pos {
        Value::IntArray(v) if v.len() == 3 => Some((v[0] >> 4, v[2] >> 4)),
        Value::List(v) if v.len() == 3 => Some((axis(&v[0])?, axis(&v[2])?)),
        Value::Compound(t) => {
            let (x, z) = t
                .get("X")
                .zip(t.get("Z"))
                .or_else(|| t.get("x").zip(t.get("z")))?;
            Some((axis(x)?, axis(z)?))
        }
        _ => None,
    }
}

impl Offset<'_> {
    fn positions_at(&self, tags: &mut Tags, names: &[&str]) -> Result<()> {
        for &name in names {
            if let Some(pos) = tags.get_mut(name) {
                vec3(pos, self.blocks, self.dy)?;
            }
        }
        Ok(())
    }

    // Imports translate all local targets together. During a swap only
    // links to one of the two displaced chunks have a new destination.
    fn link_delta(&self, locate: impl FnOnce() -> Option<Coord>) -> Result<Option<Coord>> {
        let Mapping::Swap(a, b) = self.mapping else {
            return Ok(Some(self.blocks));
        };
        let from = locate().context("invalid linked block position")?;
        let to = swapped(from, a, b);
        if from == to {
            return Ok(None);
        }
        Ok(Some(block_delta(chunk_delta(from, to)?)?))
    }

    fn link(&self, value: &mut Value) -> Result<()> {
        if let Some(delta) = self.link_delta(|| target_chunk(value))? {
            vec3(value, delta, self.dy)?;
        }
        Ok(())
    }

    fn links_at(&self, tags: &mut Tags, names: &[&str]) -> Result<()> {
        for &name in names {
            if let Some(value) = tags.get_mut(name) {
                self.link(value)?;
            }
        }
        Ok(())
    }

    /// Villager memories and lodestone trackers may refer to a remote
    /// dimension. A transfer moves only targets in its source dimension.
    fn global(&self, target: &mut Tags, pos: &str, dimension: &str) -> Result<()> {
        if !target.contains_key(pos) {
            return Ok(());
        }
        if let Some(value) = target.get_mut(dimension) {
            let (Some((from, to)), Value::String(name)) = (self.dimensions, value) else {
                return Ok(());
            };
            // A numeric folder name cannot identify a modern registry key.
            // Leave a qualified target at its original address in that case.
            if !same_dimension(name, from) || crate::world::legacy_number(to).is_some() {
                return Ok(());
            }
            if from != to {
                *name = to.to_owned();
            }
        }
        self.links_at(target, &[pos])
    }

    fn memories(&self, tags: &mut Tags) -> Result<()> {
        let Some(memories) = brain_memories(tags) else {
            return Ok(());
        };
        for (key, entry) in memories {
            let Value::Compound(memory) = entry else {
                continue;
            };
            match vanilla_path(key) {
                "breeze_jump_target" => {
                    self.positions_at(memory, &["value"])?;
                    continue;
                }
                "home"
                | "job_site"
                | "potential_job_site"
                | "meeting_point"
                | "liked_noteblock"
                | "secondary_job_site"
                | "sniffer_explored_positions"
                | "visited_block_positions"
                | "unreachable_transport_block_positions" => {}
                _ => continue,
            }
            match memory.get_mut("value") {
                Some(Value::Compound(target)) => self.global(target, "pos", "dimension")?,
                Some(Value::List(targets)) => {
                    for target in targets {
                        if let Value::Compound(entry) = target {
                            self.global(entry, "pos", "dimension")?;
                        }
                    }
                }
                // Before the memory value wrapper, the position was a direct child.
                None => self.global(memory, "pos", "dimension")?,
                _ => {}
            }
        }
        Ok(())
    }

    fn coordinates(&self, t: &mut Tags, [x, y, z]: [&str; 3]) -> Result<()> {
        pair(t, x, z, self.blocks)?;
        height(t, y, self.dy)
    }

    // Older saves split linked block positions into three numeric tags.
    // A swap must look up the target chunk, not the entity's chunk.
    fn linked_coordinates(&self, t: &mut Tags, [x, y, z]: [&str; 3]) -> Result<()> {
        if !t.contains_key(x) && !t.contains_key(y) && !t.contains_key(z) {
            return Ok(());
        }
        if let Some(delta) = self.link_delta(|| Some((axis(t.get(x)?)?, axis(t.get(z)?)?)))? {
            pair(t, x, z, delta)?;
            height(t, y, self.dy)?;
        }
        Ok(())
    }

    fn bee_sites(&self, t: &mut Tags) -> Result<()> {
        self.links_at(t, &["HivePos", "hive_pos", "FlowerPos", "flower_pos"])
    }

    fn hive_sites(
        &self,
        hive: &mut Tags,
        mut occupant: impl FnMut(&mut Tags) -> Result<()>,
    ) -> Result<()> {
        self.links_at(hive, &["FlowerPos", "flower_pos"])?;
        for (list, name) in [("Bees", "EntityData"), ("bees", "entity_data")] {
            each(hive, list, |entry| {
                if let Some(bee) = child(entry, name) {
                    occupant(bee)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    // A carried hive is a template. Follow only its saved links and leave
    // placement coordinates alone. Occupants and legacy tags may omit IDs.
    fn carried_bee(&self, bee: &mut Tags) -> Result<()> {
        if !bee.contains_key("id") || id(bee) == "bee" {
            self.bee_sites(bee)?;
        }
        Ok(())
    }

    fn carried_hive(&self, block: &mut Tags) -> Result<()> {
        if !block.contains_key("id") || matches!(id(block), "bee_nest" | "beehive") {
            self.hive_sites(block, |bee| self.carried_bee(bee))?;
        }
        Ok(())
    }

    pub(super) fn entity(&self, t: &mut Tags, depth: usize) -> Result<()> {
        self.entity_data(t, depth, None)
    }

    fn entity_data(&self, t: &mut Tags, depth: usize, template_id: Option<&str>) -> Result<()> {
        nested(depth)?;
        // Shared fields also apply to modded entities. Keep the generic
        // Mob home position separate from the older turtle-only tags.
        self.positions_at(t, &["Pos"])?;
        self.coordinates(t, ["xTile", "yTile", "zTile"])?;
        self.links_at(t, &["SleepingPos", "sleeping_pos", "home_pos"])?;
        self.linked_coordinates(t, ["SleepingX", "SleepingY", "SleepingZ"])?;
        for key in ["Leash", "leash"] {
            if let Some(pos) = t.get_mut(key) {
                // A UUID leash has no block target. Older saves use a
                // compound for both entity UUIDs and fence positions.
                if matches!(&*pos, Value::IntArray(a) if a.len() == 4)
                    || matches!(&*pos, Value::Compound(c) if !c.contains_key("X") && !c.contains_key("x"))
                {
                    continue;
                }
                self.link(pos)?;
            }
        }
        self.memories(t)?;
        if !template_id.unwrap_or_else(|| id(t)).contains(':')
            && let Some(pos) = t.get_mut("current_explosion_impact_pos")
        {
            vec3(pos, self.blocks, self.dy)?;
        }
        vibrations(t, |event| self.positions_at(event, &["pos"]))?;
        match template_id.unwrap_or_else(|| id(t)) {
            // Type-specific keys are not coordinates on unrelated records.
            // Keep old and new encodings paired across a game upgrade.
            "phantom" => {
                self.coordinates(t, ["AX", "AY", "AZ"])?;
                self.positions_at(t, &["anchor_pos"])?;
            }
            "vex" => {
                self.coordinates(t, ["BoundX", "BoundY", "BoundZ"])?;
                self.positions_at(t, &["bound_pos"])?;
            }
            "shulker" | "Shulker" => self.coordinates(t, ["APX", "APY", "APZ"])?,
            "turtle" => {
                self.coordinates(t, ["TravelPosX", "TravelPosY", "TravelPosZ"])?;
                self.linked_coordinates(t, ["HomePosX", "HomePosY", "HomePosZ"])?;
                self.links_at(t, &["HomePos"])?;
            }
            "dolphin" => {
                self.linked_coordinates(t, ["TreasurePosX", "TreasurePosY", "TreasurePosZ"])?;
                self.links_at(t, &["treasure_pos"])?;
            }
            "bee" => self.bee_sites(t)?,
            "end_crystal" | "ender_crystal" | "EnderCrystal" => {
                self.links_at(t, &["BeamTarget", "beam_target"])?;
            }
            "wandering_trader" => {
                self.positions_at(t, &["WanderTarget", "wander_target"])?;
                self.offers(t, depth)?;
            }
            "evoker" | "vindicator" | "witch" | "ravager" | "illusioner" | "pillager" => {
                self.positions_at(t, &["PatrolTarget", "patrol_target"])?;
            }
            "painting" | "Painting" | "item_frame" | "ItemFrame" | "glow_item_frame"
            | "leash_knot" | "LeashKnot" | "cushion" => {
                self.coordinates(t, ["TileX", "TileY", "TileZ"])?;
                self.positions_at(t, &["block_pos"])?;
            }
            "shulker_bullet" | "ShulkerBullet" => {
                for key in ["Owner", "Target"] {
                    if let Some(target) = child(t, key) {
                        pair(target, "X", "Z", self.blocks)?;
                        height(target, "Y", self.dy)?;
                    }
                }
            }
            "falling_block" | "FallingSand" => {
                if let Some(data) = child(t, "TileEntityData") {
                    self.block_entity(data, depth + 1)?;
                }
            }
            "arrow" | "spectral_arrow" | "trident" => {
                self.item_at(t, "weapon", depth + 1)?;
                if id(t) == "trident" {
                    self.item_at(t, "Trident", depth + 1)?;
                }
            }
            "firework_rocket" | "FireworksRocketEntity" => {
                self.item_at(t, "FireworksItem", depth + 1)?;
            }
            "spawner_minecart" | "MinecartSpawner" => self.spawner(t, depth + 1)?,
            "villager" | "zombie_villager" | "Villager" => self.offers(t, depth)?,
            _ => {}
        }
        each(t, "Passengers", |e| self.entity(e, depth + 1))?;
        if let Some(riding) = child(t, "Riding") {
            self.entity(riding, depth + 1)?;
        }
        self.inventory(t, depth + 1)
    }
}

impl Offset<'_> {
    // A cured zombie restores its old offers. Item costs can match
    // specific components, so move those targets with the result.
    fn offers(&self, t: &mut Tags, depth: usize) -> Result<()> {
        if let Some(offers) = child(t, "Offers") {
            each(offers, "Recipes", |recipe| {
                for key in ["buy", "buyB", "sell"] {
                    self.item_at(recipe, key, depth + 1)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(super) fn block_entity(&self, t: &mut Tags, depth: usize) -> Result<()> {
        nested(depth)?;
        pair(t, "x", "z", self.blocks)?;
        height(t, "y", self.dy)?;
        vibrations(t, |event| self.positions_at(event, &["pos"]))?;
        match id(t) {
            "end_gateway" | "EndGateway" => {
                self.links_at(t, &["ExitPortal", "exit_portal"])?;
            }
            "bee_nest" | "beehive" => self.hive_sites(t, |bee| {
                let inferred = (!bee.contains_key("id")).then_some("bee");
                self.entity_data(bee, depth + 1, inferred)
            })?,
            "lectern" => self.item_at(t, "Book", depth + 1)?,
            "jukebox" | "RecordPlayer" => self.item_at(t, "RecordItem", depth + 1)?,
            "vault" => {
                if let Some(config) = child(t, "config") {
                    self.item_at(config, "key_item", depth + 1)?;
                }
                if let Some(shared) = child(t, "shared_data") {
                    self.item_at(shared, "display_item", depth + 1)?;
                }
                if let Some(server) = child(t, "server_data") {
                    each(server, "items_to_eject", |item| self.item(item, depth + 1))?;
                }
            }
            "trial_spawner" => self.trial_spawner(t, depth + 1)?,
            "mob_spawner" | "spawner" | "MobSpawner" => self.spawner(t, depth + 1)?,
            _ => {}
        }
        // Structure block posX, posY and posZ are relative to the block.
        self.inventory(t, depth + 1)
    }

    // Before 1.9, the entity ID lived beside its data. Read it from the
    // enclosing spawner or weighted entry without adding an id to the template.
    fn legacy_template(&self, parent: &mut Tags, keys: [&str; 2], depth: usize) -> Result<()> {
        if let [Some(Value::String(name)), Some(Value::Compound(data))] =
            parent.get_disjoint_mut(keys)
        {
            let name = vanilla_path(name);
            self.entity_data(data, depth, Some(name))?;
        }
        Ok(())
    }

    fn spawner(&self, t: &mut Tags, depth: usize) -> Result<()> {
        let legacy = matches!(id(t), "MobSpawner" | "MinecartSpawner");
        if legacy && matches!(t.get("EntityId"), Some(Value::String(_))) {
            self.legacy_template(t, ["EntityId", "SpawnData"], depth)?;
        } else if let Some(data) = child(t, "SpawnData") {
            if let Some(entity) = child(data, "entity") {
                self.entity(entity, depth)?;
            } else {
                self.entity(data, depth)?;
            }
        }
        each(t, "SpawnPotentials", |entry| {
            if legacy {
                self.legacy_template(entry, ["Type", "Properties"], depth)?;
            }
            if let Some(entity) = child(entry, "Entity") {
                self.entity(entity, depth)?;
            }
            if let Some(entity) = child(entry, "data").and_then(|v| child(v, "entity")) {
                self.entity(entity, depth)?;
            }
            Ok(())
        })
    }

    fn trial_spawner(&self, t: &mut Tags, depth: usize) -> Result<()> {
        if let Some(entity) = child(t, "spawn_data").and_then(|data| child(data, "entity")) {
            self.entity(entity, depth)?;
        }
        // Registry references are strings. Only inline configs contain templates.
        for key in ["normal_config", "ominous_config"] {
            if let Some(config) = child(t, key) {
                each(config, "spawn_potentials", |entry| {
                    if let Some(entity) =
                        child(entry, "data").and_then(|data| child(data, "entity"))
                    {
                        self.entity(entity, depth)?;
                    }
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    fn item_at(&self, parent: &mut Tags, key: &str, depth: usize) -> Result<()> {
        if let Some(stack) = child(parent, key) {
            self.item(stack, depth)?;
        }
        Ok(())
    }

    fn inventory(&self, t: &mut Tags, depth: usize) -> Result<()> {
        for key in [
            "Item",
            "item",
            "SaddleItem",
            "ArmorItem",
            "DecorItem",
            "body_armor_item",
        ] {
            self.item_at(t, key, depth)?;
        }
        for key in ["Items", "Inventory", "HandItems", "ArmorItems", "Equipment"] {
            each(t, key, |item| self.item(item, depth))?;
        }
        if let Some(equipment) = child(t, "equipment") {
            for value in equipment.values_mut() {
                if let Value::Compound(item) = value {
                    self.item(item, depth)?;
                }
            }
        }
        Ok(())
    }

    /// Follow only item stack containers. In particular, never search
    /// minecraft:custom_data or arbitrary tag compounds for positions.
    fn item(&self, item: &mut Tags, depth: usize) -> Result<()> {
        nested(depth)?;
        let name = id(item);
        let compass = name == "compass";
        let bundle = name == "bundle";
        let crossbow = name == "crossbow";
        let hive = matches!(name, "bee_nest" | "beehive");
        if let Some(tag) = child(item, "tag") {
            if compass {
                self.global(tag, "LodestonePos", "LodestoneDimension")?;
            }
            if let Some(block) = child(tag, "BlockEntityTag") {
                if hive {
                    self.carried_hive(block)?;
                }
                each(block, "Items", |inner| self.item(inner, depth + 1))?;
            }
            if bundle {
                each(tag, "Items", |inner| self.item(inner, depth + 1))?;
            }
            if crossbow {
                each(tag, "ChargedProjectiles", |inner| {
                    self.item(inner, depth + 1)
                })?;
            }
        }
        if let Some(parts) = child(item, "components") {
            for (key, value) in parts {
                match (vanilla_path(key), value) {
                    // 24w09a stored the position directly. Later versions
                    // can also have an unbound tracker without a target.
                    ("lodestone_target", Value::Compound(target)) if compass => {
                        self.global(target, "pos", "dimension")?;
                    }
                    ("lodestone_tracker", Value::Compound(tracker)) if compass => {
                        if let Some(target) = child(tracker, "target") {
                            self.global(target, "pos", "dimension")?;
                        }
                    }
                    ("block_entity_data", Value::Compound(block)) if hive => {
                        self.carried_hive(block)?;
                    }
                    ("bees", entries) if hive => {
                        super::each_entry(key, entries, |entry| {
                            if let Some(bee) = child(entry, "entity_data") {
                                self.carried_bee(bee)?;
                            }
                            Ok(())
                        })?;
                    }
                    ("container", entries) => {
                        super::each_entry(key, entries, |slot| {
                            self.item_at(slot, "item", depth + 1)
                        })?;
                    }
                    ("bundle_contents" | "charged_projectiles", entries) => {
                        super::each_entry(key, entries, |stack| self.item(stack, depth + 1))?;
                    }
                    ("food", Value::Compound(food)) => {
                        self.item_at(food, "using_converts_to", depth + 1)?;
                    }
                    ("use_remainder", Value::Compound(stack)) => self.item(stack, depth + 1)?,
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
