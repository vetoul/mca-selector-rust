//! Section imports and status changes can cross the 26.4 biome conversion
//! stage without changing the chunk's DataVersion.
use super::Tags;
use crate::{blocks::pack, chunk_status, packing::Packing};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

const COARSE: usize = 4 * 4 * 4;
const FINE: usize = 16 * 16 * 16;

// Both palettes are X-fastest, then Z, then Y.
fn coarse_cell(i: usize) -> usize {
    let (x, z, y) = (i % 16, i / 16 % 16, i / 256);
    x / 4 + 4 * (z / 4 + 4 * (y / 4))
}

fn translate(storage: &Tags, expanding: bool) -> Result<(Value, Option<Value>)> {
    let Some(Value::List(palette)) = storage.get("palette") else {
        bail!("missing biome palette")
    };
    let count = if expanding { COARSE } else { FINE };
    ensure!(
        (1..=count).contains(&palette.len()) && palette.iter().all(|v| v.as_str().is_some()),
        "invalid biome palette"
    );
    if palette.len() == 1 {
        ensure!(
            !storage.contains_key("data"),
            "unexpected indices for a single biome"
        );
        return Ok((Value::List(palette.clone()), None));
    }
    let Some(Value::LongArray(words)) = storage.get("data") else {
        bail!("missing packed biome cells")
    };
    let bits = (palette.len() - 1).ilog2() as usize + 1;
    let layout = Packing::new(bits, false)?;
    ensure!(
        words.len() == count.div_ceil(64 / bits),
        "invalid packed biome grid size"
    );
    let index = |i| -> Result<u16> {
        let id = layout.get(words, i)?;
        ensure!(id < palette.len() as u64, "invalid biome palette index");
        Ok(id as u16)
    };
    let mut coarse = [u16::MAX; COARSE];
    let data = if expanding {
        for (i, cell) in coarse.iter_mut().enumerate() {
            *cell = index(i)?;
        }
        // Preserve the footprint shown on the map. Minecraft's boundary
        // interpolation also depends on neighbors outside the selection.
        let fine: [u16; FINE] = std::array::from_fn(|i| coarse[coarse_cell(i)]);
        pack(&fine, bits, true)
    } else {
        for i in 0..FINE {
            let cell = &mut coarse[coarse_cell(i)];
            let id = index(i)?;
            ensure!(
                *cell == u16::MAX || *cell == id,
                "biome detail would be lost in a 4 × 4 × 4 grid"
            );
            *cell = id;
        }
        if palette.len() > COARSE {
            // A modded palette can have many unused entries. Only the
            // referenced ones can be represented by the smaller grid.
            let mut compact = Vec::new();
            for cell in &mut coarse {
                let name = &palette[usize::from(*cell)];
                let id = compact.iter().position(|v| v == name).unwrap_or_else(|| {
                    compact.push(name.clone());
                    compact.len() - 1
                });
                *cell = id as u16;
            }
            let data = (compact.len() > 1).then(|| {
                let width = (compact.len() - 1).ilog2() as usize + 1;
                Value::LongArray(pack(&coarse, width, true))
            });
            return Ok((Value::List(compact), data));
        }
        pack(&coarse, bits, true)
    };
    Ok((Value::List(palette.clone()), Some(Value::LongArray(data))))
}

fn adapt(section: &mut Tags, expanding: bool) -> Result<()> {
    let (from, to) = if expanding {
        ("noise_biomes", "biomes")
    } else {
        ("biomes", "noise_biomes")
    };
    let Some(grid) = section.get(from) else {
        // Light-only boundary sections have no biome storage.
        return Ok(());
    };
    let Value::Compound(storage) = grid else {
        bail!("invalid {from} compound")
    };
    // Finished sections have no need for the temporary noise palette.
    // Keep its original compound if it carries mod-specific data.
    let discard = expanding
        && storage
            .keys()
            .all(|k| matches!(k.as_str(), "palette" | "data"));
    let (palette, data) = translate(storage, expanding)?;
    let Value::Compound(target) = section
        .entry(to.into())
        .or_insert_with(|| Value::Compound(Tags::new()))
    else {
        bail!("invalid {to} compound")
    };
    target.insert("palette".into(), palette);
    if let Some(data) = data {
        target.insert("data".into(), data);
    } else {
        target.remove("data");
    }
    if discard {
        section.remove(from);
    }
    Ok(())
}

pub(super) fn align(source: &mut Tags, dest: &Tags, version: i64) -> Result<()> {
    let pending =
        |tags: &Tags| chunk_status::pending(version, tags.get("status").and_then(Value::as_str));
    let expanding = pending(source);
    if expanding == pending(dest) {
        return Ok(());
    }
    convert_grids(source, expanding)
}

pub(crate) fn convert_grids(source: &mut Tags, expanding: bool) -> Result<()> {
    if let Some(sections) = source.get_mut("sections") {
        let Value::List(rows) = sections else {
            bail!("invalid section list")
        };
        for row in rows {
            let Value::Compound(section) = row else {
                bail!("invalid section")
            };
            let y = section
                .get("Y")
                .and_then(Value::as_i64)
                .context("missing section height")?;
            adapt(section, expanding)
                .with_context(|| format!("converting biomes in section {y}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    fn grid(count: usize, ids: &[u16]) -> Tags {
        let palette = (0..count)
            .map(|n| Value::String(format!("mod:b{n}")))
            .collect();
        Tags::from([
            ("palette".into(), Value::List(palette)),
            (
                "data".into(),
                Value::LongArray(pack(ids, (count - 1).ilog2() as usize + 1, true)),
            ),
        ])
    }

    #[test]
    fn all_packed_widths_preserve_every_cell_and_custom_tags() -> Result<()> {
        for count in [2, 3, 5, 9, 17, 33, 64] {
            let ids: Vec<u16> = (0..64).map(|i| (i % count) as u16).collect();
            let noise = Value::Compound(grid(count, &ids));
            let mut row = Tags::from([
                ("noise_biomes".into(), noise.clone()),
                (
                    "biomes".into(),
                    nbt!({"palette":["minecraft:plains"], "mod":8}),
                ),
            ]);
            adapt(&mut row, true)?;
            assert!(!row.contains_key("noise_biomes"));
            let Value::Compound(fine) = &row["biomes"] else {
                panic!()
            };
            assert_eq!(fine["mod"], nbt!(8));
            let Value::LongArray(words) = &fine["data"] else {
                panic!()
            };
            let layout = Packing::new((count - 1).ilog2() as usize + 1, false)?;
            for y in 0..16 {
                for z in 0..16 {
                    for x in 0..16 {
                        let expected = ids[y / 4 * 16 + z / 4 * 4 + x / 4];
                        assert_eq!(
                            layout.get(words, y * 256 + z * 16 + x)?,
                            u64::from(expected)
                        );
                    }
                }
            }
            adapt(&mut row, false)?;
            assert_eq!(row["noise_biomes"], noise);
        }
        Ok(())
    }

    #[test]
    fn never_drop_fine_detail_or_accept_invalid_indices() {
        for i in [1, 16, 256, 4095] {
            let mut cells = [0; FINE];
            cells[i] = 1;
            let error = translate(&grid(2, &cells), false).unwrap_err();
            assert!(error.to_string().contains("detail would be lost"));
        }
        assert!(translate(&grid(3, &[3; COARSE]), true).is_err());
        assert!(translate(&grid(2, &[1; COARSE]), false).is_err());
        assert!(translate(&grid(2, &[1; FINE]), true).is_err());
        let mut invalid = grid(2, &[1; COARSE]);
        invalid.remove("data");
        assert!(translate(&invalid, true).is_err());
    }

    #[test]
    fn unused_entries_in_large_mod_palettes_do_not_widen_noise_grid() -> Result<()> {
        let (palette, data) = translate(&grid(101, &[100; FINE]), false)?;
        assert_eq!(palette, nbt!(["mod:b100"]));
        assert!(data.is_none());
        let mut cells = [100; FINE];
        cells[..2048].fill(77);
        let (palette, data) = translate(&grid(101, &cells), false)?;
        assert_eq!(palette, nbt!(["mod:b77", "mod:b100"]));
        assert_eq!(data, Some(nbt!([L; -4294967296i64])));
        Ok(())
    }
}
