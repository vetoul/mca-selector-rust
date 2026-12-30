//! Property and ID transitions for blocks whose placement logic stays the same.
//! Determine the restriction once per resolved rule. Test it only on a used
//! palette entry, as a selection can include several save formats.
use super::block_change::{Family, family};
use anyhow::{Result, ensure};
use fastnbt::Value;

pub(super) enum Limit {
    Since(i64, &'static str),
    Before(i64, &'static str),
    Between(i64, i64, &'static str),
}

impl Limit {
    pub(super) fn for_target(id: &str, props: Option<&Value>) -> Option<&'static Self> {
        use Limit::*;
        let name = id.strip_prefix("minecraft:")?;
        // Check named palette entries only. Numeric sections can encode
        // these aliases directly in the original IDs and metadata.
        match name {
            // Before the rename, 1.13 palettes use stone_slab.
            "smooth_stone_slab" => return Some(&Since(1802, "block ID")),
            // 20w45a split water and lava from cauldron. Powder snow
            // followed one snapshot later.
            "water_cauldron" | "lava_cauldron" => return Some(&Since(2681, "block ID")),
            "powder_snow_cauldron" => return Some(&Since(2682, "block ID")),
            _ => {}
        }
        let Value::Compound(fields) = props? else {
            return None;
        };
        Some(match name {
            "cauldron" if fields.contains_key("level") => &Before(2681, "level"),
            "bell" if fields.contains_key("powered") => &Since(2203, "powered"),
            // A compact palette may omit all default fields. The input
            // state's keys alone cannot identify these layout changes.
            "jigsaw" if fields.contains_key("facing") => &Before(2520, "facing"),
            "jigsaw" if fields.contains_key("orientation") => &Since(2520, "orientation"),
            "lantern" | "soul_lantern" if fields.contains_key("waterlogged") => {
                &Since(2572, "waterlogged")
            }
            "chain" if fields.contains_key("axis") => &Since(2573, "axis"),
            "lightning_rod" if fields.contains_key("waterlogged") => &Since(2703, "waterlogged"),
            "small_dripleaf" if fields.contains_key("facing") => &Since(2703, "facing"),
            "amethyst_cluster"
            | "small_amethyst_bud"
            | "medium_amethyst_bud"
            | "large_amethyst_bud"
                if fields.contains_key("lit") =>
            {
                &Before(2712, "lit")
            }
            "decorated_pot" if fields.contains_key("cracked") => &Since(3442, "cracked"),
            "torchflower_crop" if fields.get("age").and_then(Value::as_str) == Some("2") => {
                &Before(3443, "age 2")
            }
            "creaking_heart" if fields.contains_key("creaking") => &Before(4174, "creaking"),
            "creaking_heart" if fields.contains_key("active") => &Between(4174, 4298, "active"),
            "creaking_heart" if fields.contains_key("creaking_heart_state") => {
                &Since(4298, "creaking_heart_state")
            }
            "creaking_heart" if fields.contains_key("natural") => &Since(4174, "natural"),
            "jukebox" if fields.contains_key("playlist_mode") => &Since(5124, "playlist_mode"),
            _ if fields.contains_key("powered")
                && matches!(family(id), Some((Family::Head(_), _))) =>
            {
                &Since(3571, "powered")
            }
            _ => return None,
        })
    }

    pub(super) fn check(&self, id: &str, version: i64) -> Result<()> {
        if version == 0 {
            return Ok(());
        }
        match *self {
            Self::Since(first, field) => ensure!(
                version >= first,
                "{id} {field} requires DataVersion {first} or later, got {version}"
            ),
            Self::Between(first, end, field) => ensure!(
                (first..end).contains(&version),
                "{id} {field} requires DataVersion >= {first} and DataVersion < {end}, got {version}"
            ),
            Self::Before(last, field) => ensure!(
                version < last,
                "{id} has no {field} at DataVersion {version}. Limit this edit to chunks with DataVersion < {last}"
            ),
        }
        Ok(())
    }
}
