//! Deterministic synthetic Anvil data. No game installation or personal saves required.
use crate::{
    region::{Writer, encode},
    selection::Region,
};
use anyhow::{Result, ensure};
use flate2::{Compression, write::GzEncoder};
use rayon::prelude::*;
use serde::Serialize;
use std::{fs, io::Write, path::Path};

#[derive(Serialize)]
struct Level<'a> {
    #[serde(rename = "Data")]
    data: Metadata<'a>,
}
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Metadata<'a> {
    data_version: i32,
    level_name: &'a str,
    spawn_x: i32,
    spawn_z: i32,
    spawn_y: i32,
}
#[derive(Serialize)]
#[allow(non_snake_case)]
struct Chunk {
    DataVersion: i32,
    xPos: i32,
    zPos: i32,
    yPos: i32,
    InhabitedTime: i64,
    LastUpdate: i64,
    Status: &'static str,
    sections: Vec<Section>,
}
#[derive(Serialize)]
struct Section {
    #[serde(rename = "Y")]
    y: i8,
    block_states: States,
    biomes: Biomes,
}
#[derive(Serialize)]
struct States {
    palette: Vec<Block>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<fastnbt::LongArray>,
}
#[derive(Serialize)]
struct Block {
    #[serde(rename = "Name")]
    name: &'static str,
}
#[derive(Serialize)]
struct Biomes {
    palette: Vec<&'static str>,
}

fn hills(x: f64, z: f64) -> f64 {
    let u = x + 34. * (z / 73.).sin();
    let v = z + 19. * (x / 45.).cos();
    (u / 144.).sin() * 3.5
        + (v / 113.).cos() * 3.3
        + ((u + v) / 65.).sin() * 1.8
        + ((x - z) / 19.).cos() * 0.76
        + (x / 8.).sin() * (z / 12.).cos() * 0.5
}
pub fn chunk(x: i32, z: i32, terrain: bool) -> Result<Vec<u8>> {
    encode(&chunk_nbt(x, z, terrain)?)
}

fn chunk_nbt(x: i32, z: i32, terrain: bool) -> Result<Vec<u8>> {
    let mut words = vec![0i64; 256];
    let palette = if terrain {
        for dz in 0..16 {
            for dx in 0..16 {
                let bx = x * 16 + dx;
                let bz = z * 16 + dz;
                let h = (7. + hills(bx as f64, bz as f64)).round().clamp(0., 15.) as usize;
                let color = match h {
                    0..=5 => 3,
                    6..=7 => 2,
                    8..=11 => 1,
                    12..=13 => 4,
                    _ => 5,
                };
                for y in 0..=h.max(6) {
                    let id = if y > h {
                        6
                    } else if y == h {
                        color
                    } else {
                        4
                    };
                    words[y * 16 + dz as usize] |= id << (dx * 4);
                }
            }
        }
        vec![
            "air",
            "grass_block",
            "sand",
            "gravel",
            "stone",
            "snow_block",
            "water",
        ]
    } else {
        vec![if (x + z).rem_euclid(4) == 0 {
            "sand"
        } else {
            "grass_block"
        }]
    };
    let states = States {
        palette: palette
            .into_iter()
            .map(|name| Block {
                name: match name {
                    "air" => "minecraft:air",
                    "grass_block" => "minecraft:grass_block",
                    "sand" => "minecraft:sand",
                    "gravel" => "minecraft:gravel",
                    "stone" => "minecraft:stone",
                    "snow_block" => "minecraft:snow_block",
                    _ => "minecraft:water",
                },
            })
            .collect(),
        data: terrain.then(|| fastnbt::LongArray::new(words)),
    };
    let section = Section {
        y: 3,
        block_states: states,
        biomes: Biomes {
            palette: vec!["minecraft:plains"],
        },
    };
    let t = (i64::from(x) * 193 + i64::from(z) * 317).rem_euclid(12000);
    let chunk = Chunk {
        DataVersion: 3465,
        xPos: x,
        zPos: z,
        yPos: -4,
        InhabitedTime: t,
        LastUpdate: 1234567 + t,
        Status: "minecraft:full",
        sections: vec![section],
    };
    Ok(fastnbt::to_bytes(&chunk)?)
}

pub fn generate(root: &Path, side: i32, terrain: bool) -> Result<()> {
    ensure!((1..=64).contains(&side), "side must be 1..64");
    fs::create_dir(root)?;
    fs::create_dir(root.join("region"))?;
    let mut level = GzEncoder::new(
        fs::File::create_new(root.join("level.dat"))?,
        Compression::fast(),
    );
    level.write_all(&fastnbt::to_bytes(&Level {
        data: Metadata {
            data_version: 3465,
            level_name: "Windward Isles",
            spawn_x: 0,
            spawn_z: 0,
            spawn_y: 64,
        },
    })?)?;
    level.finish()?;
    (0..side * side)
        .into_par_iter()
        .try_for_each(|i| -> Result<()> {
            let r = Region(i % side - side / 2, i / side - side / 2);
            let mut writer = Writer::create(&root.join("region").join(r.name()))?;
            let mut raw = Vec::new();
            for slot in 0..1024 {
                let (x, z) = r.chunk(slot);
                writer.encode(&mut raw, &chunk_nbt(x, z, terrain)?, 2)?;
                writer.push(slot, 1700000000 + slot as u32, &raw)?;
            }
            writer.finish()
        })
}
