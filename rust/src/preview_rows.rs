//! Raw values used by the interactive map across zoom levels and color
//! changes. Reuse the terrain's validated stamp. Never memoize script output,
//! data from other layers, partial regions, or strict exports.
use super::{Progress, Region};
use crate::overlay::{Overlay, TerrainMetric};
use hashlink::LruCache;
use std::sync::{Arc, Mutex};

// 128 rows of 8 KiB. Skip very long stamps (many external chunks) so
// retained file metadata cannot dwarf the values.
const ROWS: usize = 128;
pub(super) const MAX_STAMP: usize = 1024;
type Values = Box<[i64; 1024]>;

struct Entry {
    metric: TerrainMetric,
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

    /// Avoid projecting a second time on a zoom or height change. This is
    /// only a hint to skip work. The read after rendering still requires an
    /// exact match including the stamps of all external chunks.
    pub(super) fn missing(
        &self,
        region: Region,
        overlay: &Overlay,
        dimension: &str,
        stamp: &str,
    ) -> Option<TerrainMetric> {
        let metric = overlay.terrain_metric()?;
        if let Some(hit) = self.values.lock().unwrap().peek(&region)
            && hit.metric == metric
            && hit.dimension == dimension
            && hit.stamp.split('|').next() == Some(stamp)
        {
            return None;
        }
        Some(metric)
    }

    /// A smoothed edge can reuse a complete neighbouring row. Its terrain
    /// tile may never have been requested at this zoom, so verify every file
    /// again outside the lock. Never insert a partial row on a miss.
    pub(crate) fn neighbour(
        &self,
        region: Region,
        overlay: &Overlay,
        dimension: &str,
        path: &std::path::Path,
    ) -> Option<Values> {
        let metric = overlay.terrain_metric()?;
        let (stamp, values) = {
            let mut cache = self.values.lock().unwrap();
            let hit = cache.get(&region)?;
            if hit.metric != metric || hit.dimension != dimension {
                return None;
            }
            (hit.stamp.clone(), hit.values.clone())
        };
        let current = super::fingerprint(path).ok()?;
        super::matches_stamp(&stamp, &current, path, region)
            .ok()?
            .then_some(values)
    }

    pub(super) fn read(
        &self,
        region: Region,
        overlay: &Overlay,
        dimension: &str,
        stamp: String,
        read: impl FnOnce() -> anyhow::Result<Values>,
    ) -> anyhow::Result<Values> {
        if stamp.len() + dimension.len() > MAX_STAMP {
            return read();
        }
        let Some(metric) = overlay.terrain_metric() else {
            return read();
        };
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
    use crate::overlay::Metric;
    use anyhow::Result;

    #[test]
    fn reuse_compiled_terrain_queries_across_styles_only() -> Result<()> {
        let rows = PreviewRows::default();
        let read = |metric, data: &str, max: &str, value| -> Result<i64> {
            let overlay = Overlay::parse(metric, "0", max, None)?.with_data(data)?;
            Ok(rows.read(Region(0, 0), &overlay, "world", "v1".into(), || {
                Ok(Box::new([value; 1024]))
            })?[0])
        };
        for (i, (metric, query)) in [
            (Metric::Path, "region/Level/Sections/[1]"),
            (Metric::Path, "region/Level/Sections/[1].size"),
            (Metric::Path, r"region/Level/Sections/\[1].size"),
            (Metric::Path, "region/Level/Sections/[2].size"),
            (Metric::Path, "region/InhabitedTime"),
            (Metric::Blocks, "stone"),
            (Metric::Blocks, "stone,air"),
        ]
        .into_iter()
        .enumerate()
        {
            let n = i as i64;
            assert_eq!(read(metric, query, "10", n)?, n);
            assert_eq!(read(metric, query, "20", 99)?, n);
        }
        assert_eq!(read(Metric::Blocks, "air,minecraft:stone", "20", 99)?, 6);
        for n in 21..23 {
            for query in [
                "poi/Sections.size",
                "entities/Entities.size",
                &format!("region/{}", "x".repeat(1025)),
            ] {
                assert_eq!(read(Metric::Path, query, "30", n)?, n);
            }
            let many = (0..100)
                .map(|i| format!("mod:block_{i}"))
                .collect::<Vec<_>>()
                .join(",");
            assert_eq!(read(Metric::Blocks, &many, "30", n)?, n);
        }
        assert_eq!(read(Metric::Blocks, "stone,air", "40", 99)?, 6);
        Ok(())
    }

    #[test]
    fn reuse_only_complete_rows_for_the_same_metric_and_files() -> Result<()> {
        let rows = PreviewRows::default();
        let r = Region(-1, 0);
        let activity = &Overlay::preset(Metric::InhabitedTime);
        let version = &Overlay::preset(Metric::DataVersion);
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
            rows.read(r, version, "world", "b".into(), || anyhow::bail!("failed"))
                .is_err()
        );
        assert_eq!(
            rows.read(r, version, "world", "b".into(), || load(3))?[0],
            3
        );
        assert_eq!(
            rows.read(r, version, "other", "b".into(), || load(8))?[0],
            8
        );
        for n in 4..6 {
            for metric in [Metric::Script, Metric::Entities] {
                assert_eq!(
                    rows.read(r, &Overlay::preset(metric), "world", "b".into(), || load(n))?[0],
                    n
                );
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
            rows.read(r, version, "other", "b".into(), || load(7))?[0],
            7
        );
        Ok(())
    }
}
