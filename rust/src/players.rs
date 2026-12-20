//! Build a finite chunk selection from Java Edition player data once per filter.
use crate::{query::get, selection::Selection};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;
use flate2::read::{GzDecoder, ZlibDecoder};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
};

const LIMIT: u64 = 16 * 1024 * 1024;

fn player_name(name: &str) -> bool {
    let Some(id) = name.strip_suffix(".dat") else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
fn matches_dimension(tag: Option<&Value>, dimension: &str) -> bool {
    match tag {
        Some(Value::String(s)) => s == dimension,
        Some(Value::Int(i)) => dimension.parse::<i32>().ok() == Some(*i),
        _ => false,
    }
}
fn position(v: &Value, spawn: bool, dim: &str) -> Option<(i32, i32)> {
    if spawn {
        if let Some(respawn) = get(v, "respawn") {
            if !matches_dimension(get(respawn, "dimension"), dim) {
                return None;
            }
            return match get(respawn, "pos")? {
                Value::IntArray(pos) if pos.len() == 3 => Some((pos[0], pos[2])),
                _ => None,
            };
        }
        if !matches_dimension(get(v, "SpawnDimension"), dim) {
            return None;
        }
        Some((
            get(v, "SpawnX")?.as_i64()?.try_into().ok()?,
            get(v, "SpawnZ")?.as_i64()?.try_into().ok()?,
        ))
    } else {
        if !matches_dimension(get(v, "Dimension"), dim) {
            return None;
        }
        let Value::List(pos) = get(v, "Pos")? else {
            return None;
        };
        if pos.len() != 3 {
            return None;
        }
        let (x, z) = (pos[0].as_f64()?, pos[2].as_f64()?);
        // A fractional block to the west of zero belongs to chunk -1.
        (x.is_finite() && z.is_finite()).then_some((x.floor() as i32, z.floor() as i32))
    }
}

fn read(path: &Path) -> Result<Value> {
    let mut file = BufReader::new(fs::File::open(path)?);
    let reader: Box<dyn Read> = match file.fill_buf()? {
        [0x1f, 0x8b, ..] => Box::new(GzDecoder::new(file)),
        [0x78, ..] => Box::new(ZlibDecoder::new(file)),
        _ => Box::new(file),
    };
    let mut data = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "player record exceeds 16 MiB");
    Ok(fastnbt::from_bytes(&data)?)
}
pub(crate) fn load(spec: &str, spawn: bool) -> Result<Selection> {
    let (dir, dim) = spec
        .rsplit_once(';')
        .or_else(|| spec.split_once(':').filter(|_| !cfg!(windows)))
        .context("expected a playerdata directory and dimension separated by ;")?;
    ensure!(
        !dir.is_empty() && !dim.is_empty(),
        "missing playerdata directory or dimension"
    );
    let mut found = Selection::default();
    for item in fs::read_dir(dir)? {
        let item = item?;
        if !item.file_type()?.is_file() || !item.file_name().to_str().is_some_and(player_name) {
            continue;
        }
        let record =
            read(&item.path()).with_context(|| format!("reading {}", item.path().display()))?;
        if let Some((x, z)) = position(&record, spawn, dim) {
            found.set(x >> 4, z >> 4, true);
        }
    }
    Ok(found)
}
