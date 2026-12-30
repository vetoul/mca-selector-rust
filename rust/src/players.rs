//! Resolve player predicates once per query, before scanning terrain. A pair
//! of predicates over the same directory shares the same snapshot.
use crate::{nbt_wire::uuid, query::Progress, selection::Selection, world::World};
use anyhow::{Context, Result, ensure};
use fastnbt::{IntArray, Value};
use flate2::read::{GzDecoder, ZlibDecoder};
use libdeflater::Decompressor;
use rayon::prelude::*;
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

const LIMIT: u64 = 16 * 1024 * 1024;
// Limit simultaneous inflates even on machines with large Rayon pools.
const GROUP: usize = 32;
const BATCH: usize = 4 * GROUP;

#[derive(Deserialize)]
struct Level {
    #[serde(rename = "Data")]
    data: Metadata,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "Player")]
    player: Option<Player>,
    singleplayer_uuid: Option<Value>,
}

// Do not allocate player inventories, advancements or the world generator.
#[derive(Deserialize)]
#[allow(non_snake_case)]
struct Player {
    UUID: Option<Value>,
    UUIDMost: Option<i64>,
    UUIDLeast: Option<i64>,
    Dimension: Option<Value>,
    Pos: Option<[f64; 3]>,
    SpawnDimension: Option<Value>,
    SpawnX: Option<i32>,
    SpawnZ: Option<i32>,
    respawn: Option<Respawn>,
}

#[derive(Deserialize)]
struct Respawn {
    dimension: Value,
    pos: IntArray,
}

fn matches_dimension(tag: &Value, dimension: &str) -> bool {
    match tag {
        Value::String(s) => crate::resource_id::same_dimension(s, dimension),
        Value::Int(i) => {
            if let Some(number) = crate::world::legacy_number(dimension) {
                // Reserve vanilla IDs and avoid matching a second folder
                // with a zero-padded spelling of the same number.
                return !(-1..=1).contains(i)
                    && !number.trim_start_matches('-').starts_with('0')
                    && number.parse::<i32>().ok() == Some(*i);
            }
            dimension.parse::<i32>().ok() == Some(*i)
                || matches!(
                    (*i, crate::resource_id::vanilla_path(dimension)),
                    (0, "overworld") | (-1, "the_nether") | (1, "the_end")
                )
        }
        _ => false,
    }
}

impl Player {
    fn id(&self) -> Option<Uuid> {
        self.UUID.as_ref().and_then(uuid).or_else(|| {
            Some(Uuid::from_u64_pair(
                self.UUIDMost? as u64,
                self.UUIDLeast? as u64,
            ))
        })
    }

    fn points(&self, dim: &str) -> Points {
        let location = self.Pos.and_then(|[x, _, z]| {
            // A fractional block west of zero is in chunk -1.
            (x.is_finite() && z.is_finite() && matches_dimension(self.Dimension.as_ref()?, dim))
                .then(|| (x.floor() as i32, z.floor() as i32))
        });
        Points {
            location,
            spawn: self.spawn(dim),
        }
    }

    fn spawn(&self, dim: &str) -> Option<(i32, i32)> {
        if let Some(respawn) = &self.respawn {
            return (respawn.pos.len() == 3 && matches_dimension(&respawn.dimension, dim))
                .then(|| (respawn.pos[0], respawn.pos[2]));
        }
        // Before dimension-qualified spawn points, beds implied the Overworld.
        let matches = match &self.SpawnDimension {
            Some(d) => matches_dimension(d, dim),
            None => dim == "0" || crate::resource_id::same_dimension("minecraft:overworld", dim),
        };
        matches.then_some((self.SpawnX?, self.SpawnZ?))
    }
}

#[derive(Default)]
struct Points {
    location: Option<(i32, i32)>,
    spawn: Option<(i32, i32)>,
}

#[derive(Default)]
struct Positions {
    locations: Selection,
    spawns: Selection,
}

fn player_id(item: &fs::DirEntry) -> std::io::Result<Option<Uuid>> {
    let Some(id) = item
        .file_name()
        .to_str()
        .and_then(|s| s.strip_suffix(".dat"))
        .filter(|s| s.len() == 36)
        .and_then(|s| Uuid::try_parse(s).ok())
    else {
        return Ok(None);
    };
    Ok(item.file_type()?.is_file().then_some(id))
}

/// Cheap picker check. Stop at the first player file without reading its NBT.
/// The filter must still check its own snapshot when it runs.
pub fn has_player_files(dir: &Path) -> std::io::Result<bool> {
    for item in fs::read_dir(dir)? {
        if player_id(&item?)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Positions {
    fn add(&mut self, points: Points) {
        if let Some((x, z)) = points.location {
            self.locations.set(x >> 4, z >> 4, true);
        }
        if let Some((x, z)) = points.spawn {
            self.spawns.set(x >> 4, z >> 4, true);
        }
    }

    // Retain only coordinates between reads. Merge on the caller so workers
    // never contend on a region mask or need their own selection indexes.
    fn read_batch(
        &mut self,
        batch: &mut Vec<(PathBuf, Points)>,
        dim: &str,
        progress: Option<&Progress>,
    ) -> Result<()> {
        let read_group = |group: &mut [(PathBuf, Points)]| -> Result<()> {
            let mut reader = RecordReader::default();
            for (path, points) in group {
                ensure!(
                    !progress.is_some_and(Progress::cancelled),
                    "Filter cancelled"
                );
                *points = reader.read::<Player>(path)?.points(dim);
            }
            Ok(())
        };
        if batch.len() <= GROUP {
            read_group(batch)?;
        } else {
            batch.par_chunks_mut(GROUP).try_for_each(read_group)?;
        }
        for (_, points) in batch.drain(..) {
            self.add(points);
        }
        Ok(())
    }

    fn scan(
        &mut self,
        dir: &Path,
        dim: &str,
        skip: Option<Uuid>,
        progress: Option<&Progress>,
    ) -> Result<usize> {
        let mut count = 0;
        let mut batch = Vec::new();
        for item in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            ensure!(
                !progress.is_some_and(Progress::cancelled),
                "Filter cancelled"
            );
            let item = item?;
            let Some(id) = player_id(&item)? else {
                continue;
            };
            if Some(id) == skip {
                continue;
            }
            batch.push((item.path(), Points::default()));
            count += 1;
            if batch.len() == BATCH {
                self.read_batch(&mut batch, dim, progress)?;
            }
        }
        self.read_batch(&mut batch, dim, progress)?;
        Ok(count)
    }

    fn world(world: &World, progress: Option<&Progress>) -> Result<Self> {
        let dim = crate::world::dimension_id(&world.dimensions[world.dimension].0);
        let base = &world.base;
        let level = base.join("level.dat");
        let modern = base.join("players/data");
        let legacy = base.join("playerdata");
        let has_modern = modern.try_exists()?;
        let has_legacy = legacy.try_exists()?;
        ensure!(
            !(has_modern && has_legacy),
            "Both players/data and playerdata exist. Specify a player folder and dimension"
        );
        let mut found = Self::default();
        let mut skip = None;
        let mut embedded = false;
        if level.try_exists()? {
            let data = RecordReader::default().read::<Level>(&level)?.data;
            // In older single-player saves the in-level record wins over
            // the matching UUID file. New saves point at the file instead.
            if data.singleplayer_uuid.is_none()
                && let Some(player) = data.player
            {
                skip = player.id();
                found.add(player.points(dim));
                embedded = true;
            }
        }
        let count = if has_modern || has_legacy {
            found.scan(
                if has_modern { &modern } else { &legacy },
                dim,
                skip,
                progress,
            )?
        } else {
            0
        };
        ensure!(
            embedded || count > 0,
            "No player records found. Open the save root or specify a player folder and dimension"
        );
        Ok(found)
    }
}

#[derive(Default)]
struct RecordReader {
    codec: Option<Decompressor>,
    buffer: Vec<u8>,
}

impl RecordReader {
    fn read<T: DeserializeOwned>(&mut self, path: &Path) -> Result<T> {
        fs::File::open(path)
            .map_err(anyhow::Error::from)
            .and_then(|file| self.decode(BufReader::new(file)))
            .with_context(|| format!("reading {}", path.display()))
    }

    fn decode<T: DeserializeOwned>(&mut self, mut file: impl BufRead) -> Result<T> {
        let head = file.fill_buf()?;
        // Most player files fit in the first read. Decode a complete gzip
        // member in place without constructing a stream for every player.
        // The buffered prefix stays unconsumed for larger files, split reads
        // and gzip headers with their own checksum.
        const SMALL: usize = 32 * 1024;
        if let [0x1f, 0x8b, 8, flags, ..] = head
            && flags & 2 == 0
        {
            let codec = self.codec.get_or_insert_with(Decompressor::new);
            self.buffer.resize(SMALL, 0);
            if let Ok(len) = codec.gzip_decompress(head, &mut self.buffer) {
                return Ok(fastnbt::from_bytes(&self.buffer[..len])?);
            }
        }

        let reader: Box<dyn Read + '_> = match head {
            [0x1f, 0x8b, ..] => Box::new(GzDecoder::new(file)),
            [0x78, ..] => Box::new(ZlibDecoder::new(file)),
            _ => Box::new(file),
        };
        self.buffer.clear();
        reader.take(LIMIT + 1).read_to_end(&mut self.buffer)?;
        ensure!(
            self.buffer.len() as u64 <= LIMIT,
            "player record exceeds 16 MiB"
        );
        Ok(fastnbt::from_bytes(&self.buffer)?)
    }
}

#[derive(Default)]
pub(crate) struct Sources<'a> {
    world: Option<&'a World>,
    progress: Option<&'a Progress>,
    cache: HashMap<String, [Arc<Selection>; 2]>,
}

impl<'a> Sources<'a> {
    pub fn new(world: &'a World, progress: Option<&'a Progress>) -> Self {
        Self {
            world: Some(world),
            progress,
            ..Self::default()
        }
    }

    pub fn load(&mut self, spec: String, spawn: bool) -> Result<Arc<Selection>> {
        ensure!(
            !self.progress.is_some_and(Progress::cancelled),
            "Filter cancelled"
        );
        let index = usize::from(spawn);
        if let Some(pair) = self.cache.get(&spec) {
            return Ok(pair[index].clone());
        }
        let positions = if spec == "@world" {
            Positions::world(
                self.world.context("@world requires an open world")?,
                self.progress,
            )?
        } else {
            let (dir, dim) = spec
                .rsplit_once(';')
                .or_else(|| spec.split_once(':').filter(|_| !cfg!(windows)))
                .context("expected @world or a player directory and dimension separated by ;")?;
            ensure!(
                !dir.is_empty() && !dim.is_empty(),
                "missing player directory or dimension"
            );
            let mut positions = Positions::default();
            // A wrong folder must not turn a negated rule into every chunk.
            // A populated folder with no players in this dimension is valid.
            let count = positions.scan(Path::new(dir), dim, None, self.progress)?;
            ensure!(
                count > 0,
                "No UUID-named player .dat files in {dir}. Choose the player folder or use @world"
            );
            positions
        };
        let pair = [Arc::new(positions.locations), Arc::new(positions.spawns)];
        let result = pair[index].clone();
        self.cache.insert(spec, pair);
        Ok(result)
    }
}

#[cfg(test)]
#[path = "player_tests.rs"]
mod tests;
