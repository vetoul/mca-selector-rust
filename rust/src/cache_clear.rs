//! Invalidate all matching display variants of one dimension, in one
//! transaction. The app can capture a view without enumerating the world.
use super::{Region, Selection, Tiles};
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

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
            let range = format!("DELETE FROM {table} WHERE world>=?1 AND world<?2");
            let removed = match area {
                Area::Dimension => tx.execute(&range, params![lower, upper])?,
                Area::View([x0, z0, x1, z1]) => tx.execute(
                    &format!("{range} AND x BETWEEN ?3 AND ?4 AND z BETWEEN ?5 AND ?6"),
                    params![lower, upper, x0, x1, z0, z1],
                )?,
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

fn clear_selection(
    tx: &Transaction<'_>,
    table: &str,
    lower: &str,
    upper: &str,
    selection: &Selection,
) -> Result<usize> {
    // Seek to each distinct display key. For a small positive selection
    // this needs no scan of the other coordinates or their image blobs.
    let mut next = tx.prepare(&format!(
        "SELECT world FROM {table} WHERE world>?1 AND world<?2 ORDER BY world LIMIT 1"
    ))?;
    let mut coords = tx.prepare(&format!("SELECT x,z FROM {table} WHERE world=?1"))?;
    let mut delete = tx.prepare(&format!(
        "DELETE FROM {table} WHERE world=?1 AND x=?2 AND z=?3"
    ))?;
    let mut key = lower.to_owned();
    let mut targets = Vec::new();
    let mut count = 0;
    while let Some(variant) = next
        .query_row(params![key, upper], |row| row.get::<_, String>(0))
        .optional()?
    {
        key = variant;
        targets.clear();
        if !selection.inverted && selection.regions.len() <= 32 {
            targets.extend(
                selection
                    .regions
                    .iter()
                    .filter_map(|(&r, m)| (!m.is_empty()).then_some(r)),
            );
        } else {
            // Never update a table while walking its rows. Only keep the
            // matching coordinates of this variant in memory.
            let mut rows = coords.query([&key])?;
            while let Some(row) = rows.next()? {
                let r = Region(row.get(0)?, row.get(1)?);
                if !selection.mask(r).is_empty() {
                    targets.push(r);
                }
            }
        }
        for r in &targets {
            count += delete.execute(params![key, r.0, r.1])?;
        }
    }
    Ok(count)
}
