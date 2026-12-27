//! Raw values used by the interactive map across zoom levels and color
//! changes. Reuse the terrain's validated stamp. Never memoize script output,
//! data from other layers, partial regions, or strict exports.
use super::{Progress, Region};
use crate::overlay::Metric;
use hashlink::LruCache;
use std::sync::{Arc, Mutex};

// 128 rows of 8 KiB. Skip very long stamps (many external chunks) so
// retained file metadata cannot dwarf the values.
const ROWS: usize = 128;
const MAX_STAMP: usize = 1024;
type Values = Box<[i64; 1024]>;

struct Entry {
    metric: Metric,
    dimension: String,
    stamp: String,
    values: Values,
}

pub struct PreviewRows {
    values: Mutex<LruCache<Region, Entry>>,
    pub(super) terrain: super::preview_terrain::TerrainCache,
}

impl Default for PreviewRows {
    fn default() -> Self {
        Self {
            values: Mutex::new(LruCache::new(ROWS)),
            terrain: Default::default(),
        }
    }
}

/// Share rows between views of the same dimension. Each resolution gets
/// an independent cancellation token. Replace the rows on reload or clear.
#[derive(Default)]
pub struct PreviewSession {
    pub progress: Progress,
    pub rows: Arc<PreviewRows>,
}

impl PreviewRows {
    /// Start a new dimension or reload without reusing prior results.
    /// Workers retiring the old view still count toward the same byte cap.
    pub fn renewed(&self) -> Self {
        Self {
            values: Mutex::new(LruCache::new(ROWS)),
            terrain: self.terrain.renewed(),
        }
    }

    /// Choose which nearby regions may retain prepared terrain for a new
    /// vertical view. Empty by default, including for one-shot previews.
    pub fn focus_sources(&self, nearest: &[(Region, crate::selection::Mask)]) {
        self.terrain.focus(nearest);
    }

    /// Number of complete, active terrain sources and the total number of
    /// bytes reserved, including in-flight or recently detached sources.
    pub fn source_usage(&self) -> (usize, usize) {
        self.terrain.usage()
    }

    pub(super) fn read(
        &self,
        region: Region,
        metric: Metric,
        dimension: &str,
        stamp: String,
        read: impl FnOnce() -> anyhow::Result<Values>,
    ) -> anyhow::Result<Values> {
        if stamp.len() + dimension.len() > MAX_STAMP
            || !matches!(
                metric,
                Metric::InhabitedTime
                    | Metric::LastUpdate
                    | Metric::DataVersion
                    | Metric::BlockEntities
                    | Metric::AverageHeight
                    | Metric::Timestamp
            )
        {
            return read();
        }
        {
            let mut cache = self.values.lock().unwrap();
            if let Some(hit) = cache.get(&region)
                && hit.metric == metric
                && hit.dimension == dimension
                && hit.stamp == stamp
            {
                return Ok(hit.values.clone());
            }
        }
        let values = read()?;
        self.values.lock().unwrap().insert(
            region,
            Entry {
                metric,
                dimension: dimension.to_owned(),
                stamp,
                values: values.clone(),
            },
        );
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn reuse_only_complete_rows_for_the_same_metric_and_files() -> Result<()> {
        let rows = PreviewRows::default();
        let r = Region(-1, 0);
        let activity = Metric::InhabitedTime;
        let load = |n| Ok(Box::new([n; 1024]));
        assert_eq!(
            rows.read(r, activity, "world", "a".into(), || load(1))?[0],
            1
        );
        assert_eq!(
            rows.read(r, activity, "world", "a".into(), || panic!("cache miss"))?[0],
            1
        );
        assert_eq!(
            rows.read(r, activity, "world", "b".into(), || load(2))?[0],
            2
        );
        assert!(
            rows.read(
                r,
                Metric::DataVersion,
                "world",
                "b".into(),
                || anyhow::bail!("failed")
            )
            .is_err()
        );
        assert_eq!(
            rows.read(r, Metric::DataVersion, "world", "b".into(), || load(3))?[0],
            3
        );
        assert_eq!(
            rows.read(r, Metric::DataVersion, "other", "b".into(), || load(8))?[0],
            8
        );
        for n in 4..6 {
            for metric in [
                Metric::Script,
                Metric::Blocks,
                Metric::Path,
                Metric::Entities,
            ] {
                assert_eq!(rows.read(r, metric, "world", "b".into(), || load(n))?[0], n);
            }
            assert_eq!(
                rows.read(r, activity, "world", "b".repeat(MAX_STAMP + 1), || load(n))?[0],
                n
            );
        }
        for i in 0..ROWS as i32 {
            rows.read(Region(i, 0), activity, "world", "a".into(), || load(6))?;
        }
        assert_eq!(rows.values.lock().unwrap().len(), ROWS);
        assert_eq!(
            rows.read(r, Metric::DataVersion, "other", "b".into(), || load(7))?[0],
            7
        );
        Ok(())
    }
}
