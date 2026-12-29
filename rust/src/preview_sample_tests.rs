//! Prove the streaming path actually produces values, independent of the
//! fallback that a normal preview is allowed to use.
use super::*;
use crate::{
    fixture,
    overlay::Metric,
    region::{Writer, encode_as},
};
use std::io::Read;

fn sample<'a>(
    tiles: &'a Tiles,
    session: &'a PreviewSession,
    region: Region,
    overlay: &'a Overlay,
    stride: usize,
) -> Result<Preview<'a>> {
    let mut preview = Preview::new(session, &tiles.prefix, Some(overlay));
    tiles.tile_at(
        region,
        stride,
        Some(&mut preview),
        WriteMode::View,
        Vec::new(),
        || false,
    )?;
    Ok(preview)
}

#[test]
fn first_draw_samples_match_separate_reads_across_codecs_and_signed_times() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("sample");
    let dir = root.join("region");
    fs::create_dir_all(&dir)?;
    let region = Region(-1, 0);
    let mut writer = Writer::create(&dir.join(region.name()))?;
    for (i, method) in [(1023, 2), (285, 3), (3, 1), (508, 4)] {
        let (x, z) = region.chunk(i);
        let mut bytes = Vec::new();
        flate2::read::ZlibDecoder::new(&fixture::chunk(x, z, true)?[5..])
            .read_to_end(&mut bytes)?;
        writer.push(i, u32::MAX - i as u32, &encode_as(&bytes, method)?)?;
    }
    writer.finish()?;
    let path =
        Overlay::preset(Metric::Path).with_data("region/sections/[0]/block_states/palette.size")?;
    for (n, overlay) in [
        Overlay::preset(Metric::Timestamp),
        Overlay::preset(Metric::InhabitedTime),
        Overlay::preset(Metric::DataVersion),
        Overlay::preset(Metric::LastUpdate),
        Overlay::preset(Metric::AverageHeight),
        Overlay::preset(Metric::BlockEntities),
        Overlay::preset(Metric::Blocks),
        path,
    ]
    .into_iter()
    .enumerate()
    {
        let tiles = Tiles::open(
            &root,
            &tmp.path().join(format!("db{n}")),
            Display::default(),
        )?;
        let session = PreviewSession::default();
        let expected = overlay.read(&root, region)?;
        assert_eq!(expected[0], 0);
        if overlay.metric == Metric::Timestamp {
            assert_eq!(expected[1023], -1024);
        }
        if overlay.metric == Metric::Path {
            assert_eq!(expected[285], 7);
        }
        let preview = sample(&tiles, &session, region, &overlay, 1)?;
        assert!(preview.unreadable.slots.is_empty());
        assert_eq!(
            preview.samples.as_ref(),
            Some(&expected),
            "{:?}",
            overlay.metric
        );
        let second = sample(&tiles, &session, region, &overlay, 1)?;
        assert!(second.samples.is_none());
        let (tile, damage) = tiles.preview_tracked(region, Some(overlay.clone()), 4, &session)?;
        assert!(damage.is_none());
        assert_eq!(tile.values.as_ref(), Some(&expected));
        // A different stride still streams terrain, but it already has a
        // complete row for this metric and file revision.
        assert!(
            sample(&tiles, &session, region, &overlay, 8)?
                .samples
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn a_bad_overlay_is_not_terrain_damage_and_a_bad_slot_discards_the_row() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("region");
    fs::create_dir_all(&dir)?;
    let tiles = Tiles::open(tmp.path(), &tmp.path().join("db"), Display::default())?;
    let session = PreviewSession::default();
    let overlay = Overlay::preset(Metric::InhabitedTime);
    for damaged in [false, true] {
        let region = Region(0, i32::from(damaged));
        let z = region.1 * 32;
        let mut writer = Writer::create(&dir.join(region.name()))?;
        writer.push(1, 1, &fixture::chunk(1, z, true)?)?;
        let bytes = fastnbt::to_bytes(&fastnbt::nbt!({
            "DataVersion":3465i32, "xPos":2i32, "zPos":z, "yPos":-4i32,
            "InhabitedTime":"wrong type", "sections":[]
        }))?;
        let raw = if damaged {
            vec![0, 0, 0, 2, 2, 0]
        } else {
            encode_as(&bytes, 2)?
        };
        writer.push(2, 2, &raw)?;
        writer.finish()?;
        let preview = sample(&tiles, &session, region, &overlay, 1)?;
        assert!(preview.samples.is_none());
        assert_eq!(
            preview.unreadable.slots.contains(2),
            damaged,
            "{:?}",
            preview.unreadable
        );
        assert_eq!(preview.stamp.is_none(), damaged);
        let got = tiles.preview_tracked(region, Some(overlay.clone()), 4, &session);
        if damaged {
            let (tile, damage) = got?;
            assert!(damage.unwrap().slots.contains(2));
            let values = tile.values.unwrap();
            assert_eq!(values[2], 0);
            assert_eq!(values[1], (193 + i64::from(z) * 317) % 12000);
        } else {
            assert!(got.is_err());
            let (_, damage) = tiles.preview_tracked(region, None, 4, &session)?;
            assert!(damage.is_none());
        }
    }
    Ok(())
}
