//! Share metadata already decoded for overlay totals with the query cache.
//! A partial sum may consume a complete column but must never create one.
use super::{Checks, Fields, Mask, Needs, Region, World, agrees, cache_root};
use crate::{overlay::Metric, query::Progress, region::Reader, selection::Selection};
use anyhow::{Result, ensure};
use std::sync::atomic::Ordering;

pub(crate) struct Totals<'a> {
    checks: Checks,
    world: &'a World,
    needs: Needs,
    progress: Option<&'a Progress>,
}

impl<'a> Totals<'a> {
    pub(crate) fn open(
        world: &'a World,
        selection: &Selection,
        metric: Metric,
        progress: Option<&'a Progress>,
    ) -> Option<Self> {
        let mut checks = Checks::prepare(
            &world.base,
            &world.root,
            &world.layers,
            &world.revision,
            false,
            &cache_root()?,
        )?;
        // A DataVersion sum uses the root value only. A version filter
        // also accepts legacy Level tags, so do not reuse it for a sum.
        let needs = Needs {
            activity: metric == Metric::InhabitedTime,
            last_update: metric == Metric::LastUpdate,
            ..Default::default()
        };
        if needs.shared_columns() {
            checks.known = checks
                .read(
                    &world.revision,
                    Some(&world.regions),
                    &needs,
                    Some(selection),
                    progress,
                )
                .unwrap_or_default();
        }
        Some(Self {
            checks,
            world,
            needs,
            progress,
        })
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.progress.is_some_and(Progress::cancelled),
            "Overlay scan cancelled"
        );
        Ok(())
    }

    pub(crate) fn read(
        &self,
        pos: Region,
        selected: Mask,
        value: impl Fn(&[u8], Option<&Fields>) -> Result<i64>,
    ) -> Result<Box<[i64; 1024]>> {
        let occupied = self.world.regions[&pos];
        let mut pending = selected;
        let cached = &self.checks.known.columns;
        let ticks = if self.needs.activity {
            cached.activity(pos)
        } else if self.needs.last_update {
            cached.last_update(pos)
        } else {
            None
        };
        let mut values = if let Some(row) = ticks {
            pending = self
                .checks
                .known
                .exceptions
                .get(&pos)
                .map_or_else(Mask::default, |exceptions| selected.intersect(*exceptions));
            if pending != selected
                && let Some(progress) = self.progress
            {
                progress.verified_regions.fetch_add(1, Ordering::Relaxed);
            }
            if pending.is_empty() {
                return Ok(row);
            }
            row
        } else {
            Box::new([0; 1024])
        };

        let complete = pending == occupied;
        let mut file = Reader::open_for_scan(&self.world.layers.region, pos, &pending, complete)?;
        ensure!(
            file.mask == occupied,
            "Region changed. Reload the world first."
        );
        let mut columns = if complete {
            self.checks.collect_columns(pos, &self.needs)
        } else {
            Default::default()
        };
        let mut exceptions = Mask::default();
        let (mut buf, mut nbt) = (Vec::new(), Vec::new());
        for i in file.scan_order(pending) {
            self.check()?;
            let (method, bytes) = file.decode_view(i, &mut buf, &mut nbt)?;
            // A filter may reject unrelated tags that the overlay ignores.
            // In that case the overlay reads its own fields and the next
            // search still has to inspect this slot.
            let fields = Fields::read(bytes).ok();
            values[i] = value(bytes, fields.as_ref())?;
            if complete {
                let (x, z) = pos.chunk(i);
                if let Some(fields) = fields.as_ref().filter(|f| agrees(f, method, x, z)) {
                    columns.record(i, fields);
                } else {
                    exceptions.set(i, true);
                }
            }
        }
        if complete {
            self.checks.remember(pos, &occupied, &exceptions, columns);
        }
        Ok(values)
    }

    pub(crate) fn finish(self) -> Result<()> {
        self.world.check_revision_while(|| self.check())?;
        self.check()?;
        let _ = self.checks.save(self.world);
        Ok(())
    }
}
