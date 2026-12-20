//! Numeric per-chunk overlays. Decode just the requested metadata and store raw
//! values for the status bar, independent of the chosen display range.
use crate::{
    overlay_data::Data,
    query::{duration, timestamp},
    region::Reader,
    selection::Region,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, de::IgnoredAny};
use std::{path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Metric {
    #[default]
    InhabitedTime,
    LastUpdate,
    Timestamp,
    DataVersion,
    Entities,
    BlockEntities,
    AverageHeight,
    Blocks,
    Path,
    Script,
}
impl Metric {
    pub const ALL: [Self; 10] = [
        Self::InhabitedTime,
        Self::LastUpdate,
        Self::Timestamp,
        Self::DataVersion,
        Self::Entities,
        Self::BlockEntities,
        Self::AverageHeight,
        Self::Blocks,
        Self::Path,
        Self::Script,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::InhabitedTime => "InhabitedTime",
            Self::LastUpdate => "LastUpdate",
            Self::Timestamp => "Timestamp",
            Self::DataVersion => "DataVersion",
            Self::Entities => "#Entities",
            Self::BlockEntities => "#TileEntities",
            Self::AverageHeight => "AverageHeight",
            Self::Blocks => "#Blocks",
            Self::Path => "Path",
            Self::Script => "Script",
        }
    }
    pub fn parse(name: &str) -> Result<Self> {
        if name.eq_ignore_ascii_case("Custom") {
            return Ok(Self::Path);
        }
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow::anyhow!("unsupported overlay {name}"))
    }
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn default_range(self) -> (i64, i64) {
        match self {
            Self::InhabitedTime => (0, 12000),
            Self::LastUpdate => (0, 2400000),
            Self::Timestamp => (1577836800, 1893456000),
            Self::DataVersion => (0, 5000),
            Self::Entities | Self::BlockEntities => (0, 64),
            Self::AverageHeight => (-64, 320),
            Self::Blocks => (0, 16384),
            Self::Path | Self::Script => (0, 24),
        }
    }
    pub fn default_data(self) -> Option<&'static str> {
        match self {
            Self::Blocks => Some("stone"),
            Self::Path => Some("region/sections.size"),
            Self::Script => Some(r#"region.getList("sections")?.size() ?? 0"#),
            _ => None,
        }
    }
    fn value(self, s: &str) -> Result<i64> {
        match self {
            Self::Timestamp => timestamp(s),
            Self::InhabitedTime | Self::LastUpdate => duration(s),
            _ => Ok(s.parse()?),
        }
    }
    pub fn read(self, root: &Path, r: Region) -> Result<Box<[i64; 1024]>> {
        self.read_layers(&crate::world::Layers::standard(root), r)
    }
    pub(crate) fn read_layers(
        self,
        root: &crate::world::Layers,
        r: Region,
    ) -> Result<Box<[i64; 1024]>> {
        if let Some(text) = self.default_data() {
            return Data::parse(self, text)?.read(root, r);
        }
        let mut region = Reader::open(&root.region, r)?;
        let dir = &root.entities;
        let mut entities = if self == Self::Entities && dir.join(r.name()).try_exists()? {
            Some(Reader::open(dir, r)?)
        } else {
            None
        };
        let mut values = Box::new([0; 1024]);
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        for i in region.mask.indices() {
            if self == Self::Timestamp {
                values[i] = region.slots[i].timestamp.into();
                continue;
            }
            let reader = entities
                .as_mut()
                .filter(|reader| reader.mask.contains(i))
                .unwrap_or(&mut region);
            let (_, data) = reader.decode_view(i, &mut buf, &mut data)?;
            values[i] = match self {
                Self::AverageHeight => crate::heights::average(data)?,
                Self::Entities | Self::BlockEntities => {
                    let fields: Counts = fastnbt::from_bytes(data)?;
                    let counts = fields.level.as_deref().unwrap_or(&fields);
                    if self == Self::Entities {
                        counts.entities.len() as i64
                    } else {
                        counts.blocks.len() as i64
                    }
                }
                _ => {
                    let fields: Times = fastnbt::from_bytes(data)?;
                    let body = fields.level.as_deref().unwrap_or(&fields);
                    match self {
                        Self::InhabitedTime => body.ticks,
                        Self::LastUpdate => body.updated,
                        _ => fields.version.into(),
                    }
                }
            }
        }
        Ok(values)
    }
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Counts {
    #[serde(rename = "Entities")]
    entities: Vec<IgnoredAny>,
    #[serde(rename = "block_entities", alias = "TileEntities")]
    blocks: Vec<IgnoredAny>,
    #[serde(rename = "Level")]
    level: Option<Box<Counts>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Times {
    #[serde(rename = "InhabitedTime")]
    ticks: i64,
    #[serde(rename = "LastUpdate")]
    updated: i64,
    #[serde(rename = "DataVersion")]
    version: i32,
    #[serde(rename = "Level")]
    level: Option<Box<Times>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub metric: Metric,
    pub low: i64,
    pub high: i64,
    hues: Option<(f32, f32)>,
    data: Option<Arc<Data>>,
}
impl Overlay {
    pub fn preset(metric: Metric) -> Self {
        let (low, high) = metric.default_range();
        Self {
            metric,
            low,
            high,
            hues: None,
            data: None,
        }
    }
    pub fn parse(metric: Metric, min: &str, max: &str, hues: Option<(f32, f32)>) -> Result<Self> {
        let (low, high) = (metric.value(min.trim())?, metric.value(max.trim())?);
        ensure!(low < high, "overlay minimum must be below maximum");
        if let Some((a, b)) = hues {
            ensure!(
                (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b),
                "hues must range from 0 to 1"
            );
        }
        Ok(Self {
            metric,
            low,
            high,
            hues,
            data: None,
        })
    }
    pub fn with_data(mut self, text: &str) -> Result<Self> {
        self.data = Some(Arc::new(Data::parse(self.metric, text)?));
        Ok(self)
    }
    pub fn read(&self, root: &Path, r: Region) -> Result<Box<[i64; 1024]>> {
        self.read_layers(&crate::world::Layers::standard(root), r)
    }
    pub(crate) fn read_layers(
        &self,
        root: &crate::world::Layers,
        r: Region,
    ) -> Result<Box<[i64; 1024]>> {
        match &self.data {
            Some(data) => data.read(root, r),
            None => self.metric.read_layers(root, r),
        }
    }
    pub fn color(&self, value: i64) -> u32 {
        let span = i128::from(self.high) - i128::from(self.low);
        let fraction =
            ((i128::from(value) - i128::from(self.low)) as f32 / span as f32).clamp(0., 1.);
        let rgb = if let Some((a, b)) = self.hues {
            let h = (a + (b - a) * fraction) * 6.;
            [0., 4., 2.].map(|i| (((h + i) % 6. - 3.).abs() - 1.).clamp(0., 1.) * 255.)
        } else {
            let mid = [20., 209., 181.];
            let (a, b, t) = if fraction < 0.5 {
                ([19., 61., 148.], mid, fraction * 2.)
            } else {
                (mid, [255., 166., 43.], fraction * 2. - 1.)
            };
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        u32::from_le_bytes([
            rgb[0].round() as u8,
            rgb[1].round() as u8,
            rgb[2].round() as u8,
            255,
        ])
    }
    pub fn paint(&self, pixels: &mut [u8], values: &[i64; 1024]) -> Result<()> {
        self.paint_at(pixels, values, 1)
    }
    pub(crate) fn paint_at(
        &self,
        pixels: &mut [u8],
        values: &[i64; 1024],
        stride: usize,
    ) -> Result<()> {
        ensure!(
            stride.is_power_of_two() && stride <= 16,
            "invalid overlay stride"
        );
        let width = 512 / stride;
        let per_chunk = 16 / stride;
        ensure!(
            pixels.len() == width * width * 4,
            "invalid overlay dimensions"
        );
        let colors = values.map(|v| self.color(v));
        #[cfg(feature = "desktop")]
        {
            use crate::gpu::Heat;
            static GPU: std::sync::OnceLock<Option<Heat>> = std::sync::OnceLock::new();
            if stride == 1
                && let Some(gpu) = GPU.get_or_init(|| Heat::new().ok())
                && gpu.blend_in_place(pixels, &colors).is_ok()
            {
                return Ok(());
            }
        }
        for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let color =
                colors[(i / (width * per_chunk)) * 32 + (i % width) / per_chunk].to_le_bytes();
            for c in 0..3 {
                pixel[c] = ((pixel[c] as f32 * 0.32 + color[c] as f32 * 0.68) * pixel[3] as f32
                    / 255.)
                    .round() as u8;
            }
        }
        Ok(())
    }
}
