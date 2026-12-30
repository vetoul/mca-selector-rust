//! Invalidate all matching display variants of one dimension, in one
//! transaction. The app can capture a view without enumerating the world.
use super::{Region, Selection, Tiles};
use crate::selection::Mask;
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, Statement, Transaction, TransactionBehavior, params};

enum Area<'a> {
    Dimension,
    View([i32; 4]),
    Selected(&'a Selection),
}

impl Tiles {
    /// One selected chunk invalidates the whole region image at every zoom.
    pub fn clear(&mut self, selection: &Selection) -> Result<usize> {
        if selection.regions.is_empty() {
            return if selection.inverted {
                self.evict(Area::Dimension)
            } else {
                Ok(0)
            };
        }
        self.evict(Area::Selected(selection))
    }

    /// Inclusive region coordinates at the time the clear command was issued.
    pub fn clear_visible(&mut self, bounds: [i32; 4]) -> Result<usize> {
        self.evict(Area::View(bounds))
    }

    fn evict(&mut self, area: Area<'_>) -> Result<usize> {
        // The key ends the canonical directory with ':'. Under SQLite's
        // BINARY collation ';' is its immediate successor. Unlike LIKE this
        // is literal for underscores, percent signs and case-sensitive paths.
        let lower = &self.prefix;
        let upper = format!("{};", lower.strip_suffix(':').expect("tile key delimiter"));
        let tx = self
            .store
            .as_mut()
            .context("Tile cache unavailable")?
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut count = 0;
        let checks = tx.table_exists(None, "coordinate_checks")?;
        for table in ["tiles", "previews", "coordinate_checks"] {
            if table == "coordinate_checks" && !checks {
                continue;
            }
            let removed = match area {
                Area::Dimension => tx.execute(
                    &format!("DELETE FROM {table} WHERE world>=?1 AND world<?2"),
                    params![lower, upper],
                )?,
                Area::View(bounds) => {
                    // Keep the z predicate for interior columns. Tuple
                    // bounds also skip unrelated rows on both outer edges.
                    let mut view = tx.prepare(&format!(
                        "DELETE FROM {table} WHERE world=?1
                         AND (x,z) BETWEEN (?2,?3) AND (?4,?5) AND z BETWEEN ?3 AND ?5"
                    ))?;
                    let [x0, z0, x1, z1] = bounds;
                    variants(&tx, table, lower, &upper, |key| {
                        view.execute(params![key, x0, z0, x1, z1])
                    })?
                }
                Area::Selected(selection) => clear_selection(&tx, table, lower, &upper, selection)?,
            };
            if table != "coordinate_checks" {
                count += removed;
            }
        }
        tx.commit()?;
        Ok(count)
    }
}

// Fix the leading column of the (world, x, z) index before asking for
// coordinates. A range on world alone would scan every variant's rows.
fn variants(
    tx: &Transaction<'_>,
    table: &str,
    lower: &str,
    upper: &str,
    mut evict: impl FnMut(&str) -> rusqlite::Result<usize>,
) -> rusqlite::Result<usize> {
    let mut next = tx.prepare(&format!(
        "SELECT world FROM {table} WHERE world>?1 AND world<?2 ORDER BY world LIMIT 1"
    ))?;
    let mut key = lower.to_owned();
    let mut count = 0;
    while let Some(variant) = next
        .query_row(params![key, upper], |row| row.get::<_, String>(0))
        .optional()?
    {
        key = variant;
        count += evict(&key)?;
    }
    Ok(count)
}

// A single-row seek releases the read cursor before any DELETE. The
// coordinate order is the same as Region's BTreeMap order.
fn following(
    seek: &mut Statement<'_>,
    key: &str,
    after: Region,
) -> rusqlite::Result<Option<Region>> {
    seek.query_row(params![key, after.0, after.1], |row| {
        Ok(Region(row.get(0)?, row.get(1)?))
    })
    .optional()
}

fn clear_selection(
    tx: &Transaction<'_>,
    table: &str,
    lower: &str,
    upper: &str,
    selection: &Selection,
) -> rusqlite::Result<usize> {
    let mut delete = tx.prepare(&format!(
        "DELETE FROM {table} WHERE world=?1 AND x=?2 AND z=?3"
    ))?;
    if selection.inverted {
        // A large inverted selection can have many more exclusions than
        // cached regions. Walk only stored keys, closing the read cursor
        // before each batch of writes. Memory stays bounded even on a
        // completely filled coordinate index.
        const BATCH: usize = 256;
        let mut scan = tx.prepare(&format!(
            "SELECT x,z FROM {table} WHERE world=?1 AND (x,z)>(?2,?3) ORDER BY x,z"
        ))?;
        let mut targets = Vec::with_capacity(BATCH);
        return variants(tx, table, lower, upper, |key| {
            let mut count = 0;
            let mut after = (i64::MIN, 0);
            loop {
                targets.clear();
                let mut rows = scan.query(params![key, after.0, after.1])?;
                while let Some(row) = rows.next()? {
                    let r = Region(row.get(0)?, row.get(1)?);
                    if !selection
                        .regions
                        .get(&r)
                        .is_some_and(|mask| **mask == Mask::FULL)
                    {
                        targets.push(r);
                        if targets.len() == BATCH {
                            after = (i64::from(r.0), r.1);
                            break;
                        }
                    }
                }
                drop(rows);
                for &Region(x, z) in &targets {
                    count += delete.execute(params![key, x, z])?;
                }
                if targets.len() < BATCH {
                    return Ok(count);
                }
            }
        });
    }

    let mut seek = tx.prepare(&format!(
        "SELECT x,z FROM {table} WHERE world=?1 AND (x,z)>(?2,?3) ORDER BY x,z LIMIT 1"
    ))?;
    variants(tx, table, lower, upper, |key| {
        let mut count = 0;
        let mut selected = selection.regions.range(..);
        while let Some((&r, mask)) = selected.next() {
            if mask.is_empty() {
                continue;
            }
            if delete.execute(params![key, r.0, r.1])? != 0 {
                count += 1;
            } else if selection.regions.len() > 1 {
                // Skip uncached areas of a large selection in one seek.
                let Some(next) = following(&mut seek, key, r)? else {
                    break;
                };
                selected = selection.regions.range(next..);
            }
        }
        Ok(count)
    })
}
