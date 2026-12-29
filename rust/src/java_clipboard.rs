//! Clipboard interchange with the Windows release of MCA Selector 2.9.
//! Match the exact Java wire descriptors produced by ClipboardSelection.
//! No general object parser, dynamic class loading or path deserialization.
use anyhow::{Context, Result, ensure};
use clipboard_win::{Clipboard as Guard, raw};
use mca_selector::selection::{Mask, Region, Selection};
use mca_selector::world::Layers;
#[cfg(test)]
use std::path::Path;

const FLAVOR: &str = "JAVA_DATAFLAVOR:application/x-java-serialized-object; class=net.querz.mcaselector.selection.SelectionData";
const LIMIT: usize = 32 * 1024 * 1024;
const MAX_REGIONS: usize = 200_000;

// Class names, serialVersionUIDs and field types from the reference JAR.
// The two cached bounds are null when DialogHelper copies the selection.
const ROOT: &[u8] = b"\xac\xed\x00\x05\
    sr\x00-net.querz.mcaselector.selection.SelectionData$\xcc\xc4+\x0b&\xa8\xb7\x02\x00\x04\
    L\x00\x03maxt\x00*Lnet/querz/mcaselector/util/point/Point2i;\
    L\x00\x03minq\x00~\x00\x01\
    L\x00\tselectiont\x00+Lnet/querz/mcaselector/selection/Selection;\
    L\x00\x05worldt\x00+Lnet/querz/mcaselector/io/WorldDirectories;xppp\
    sr\x00)net.querz.mcaselector.selection.Selection\x85\x8fE\xd8\xc0\xdd\x15\x8c\x02\x00\x02\
    Z\x00\x08invertedL\x00\tselectiont\x004Lit/unimi/dsi/fastutil/longs/Long2ObjectOpenHashMap;xp";
const MAP: &[u8] = b"sr\x002it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap\
    \0\0\0\0\0\0\0\0\x03\x00\x02F\x00\x01fI\x00\x04size\
    xr\x002it.unimi.dsi.fastutil.longs.AbstractLong2ObjectMap\xbbo\x85\x9aK<z\x0e\x02\x00\x00\
    xr\x007it.unimi.dsi.fastutil.longs.AbstractLong2ObjectFunction\xbbo\x85\x9aK<z\x0e\x02\x00\x01\
    L\x00\x0bdefRetValuet\x00\x12Ljava/lang/Object;xpp\x3f\x40\0\0";
const SET: &[u8] =
    b"sr\x00(net.querz.mcaselector.selection.ChunkSet7\xea3\x06\xfe\x96\"\xa2\x02\x00\x02\
    S\x00\x07setBits[\x00\x05wordst\x00\x02[Jxp";
const ARRAY: &[u8] = b"ur\x00\x02[Jx \x04\xb5\x12\xb1u\x93\x02\x00\x00xp";
const SET_REF: &[u8] = b"sq\x00~\x00\x0d";
const ARRAY_REF: &[u8] = b"uq\x00~\x00\x10";
const WORLD: &[u8] =
    b"sr\x00)net.querz.mcaselector.io.WorldDirectories\x97\xb5Fr\xc0\xb3\xadT\x02\x00\x03\
    L\x00\x08entitiest\x00\x0eLjava/io/File;";
const FILE: &[u8] = b"sr\x00\x0cjava.io.File\x04-\xa4E\x0e\r\xe4\xff\x03\x00\x01L\x00\x04patht\x00\x12Ljava/lang/String;xp";

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    let (field, tail) = input
        .split_first_chunk::<N>()
        .context("Truncated Java selection")?;
    *input = tail;
    Ok(*field)
}

fn expect(input: &mut &[u8], descriptor: &[u8]) -> Result<()> {
    *input = input
        .strip_prefix(descriptor)
        .context("Unexpected clipboard data. Copy from MCA Selector 2.9 again.")?;
    Ok(())
}

fn decode(mut data: &[u8]) -> Result<Selection> {
    ensure!(data.len() <= LIMIT, "Java selection exceeds 32 MiB");
    expect(&mut data, ROOT)?;
    let [inverted] = take(&mut data)?;
    ensure!(inverted <= 1, "Invalid selection flag");
    expect(&mut data, MAP)?;
    let count = u32::from_be_bytes(take(&mut data)?) as usize;
    ensure!(
        count <= MAX_REGIONS && count <= data.len() / 11,
        "Invalid Java selection size"
    );
    let mut selection = Selection {
        inverted: inverted == 1,
        ..Default::default()
    };
    let mut first = true;
    for _ in 0..count {
        expect(&mut data, b"w\x08")?;
        let region = Region::new(
            i32::from_be_bytes(take(&mut data)?),
            i32::from_be_bytes(take(&mut data)?),
        )?;
        let mask = if data.first() == Some(&b'p') {
            data = &data[1..];
            Mask::FULL
        } else {
            expect(&mut data, if first { SET } else { SET_REF })?;
            let set_bits = u16::from_be_bytes(take(&mut data)?);
            expect(&mut data, if first { ARRAY } else { ARRAY_REF })?;
            first = false;
            ensure!(
                u32::from_be_bytes(take(&mut data)?) == 16,
                "Invalid Java mask size"
            );
            let mut mask = Mask::default();
            for word in &mut mask.0 {
                *word = u64::from_be_bytes(take(&mut data)?);
            }
            ensure!(
                mask.len() == u32::from(set_bits) && set_bits != 0,
                "Invalid Java mask population"
            );
            mask
        };
        ensure!(
            selection.regions.insert(region, mask.into()).is_none(),
            "Duplicate clipboard region"
        );
    }
    expect(&mut data, b"x")?;
    // Stop at the map boundary. Even well-formed java.io.File objects may
    // refer to remote or unintended locations. Never stat those paths.
    ensure!(
        data.starts_with(WORLD) || data == b"p",
        "Missing Java selection footer"
    );
    Ok(selection)
}

fn reference(out: &mut Vec<u8>, index: u32) {
    out.push(b'q');
    out.extend_from_slice(&(0x7e_0000 + index).to_be_bytes());
}

fn encode(selection: &Selection, layers: &Layers) -> Result<Vec<u8>> {
    ensure!(
        selection.regions.len() <= MAX_REGIONS,
        "Too many regions for the Java clipboard"
    );
    let mut out = ROOT.to_vec();
    out.push(u8::from(selection.inverted));
    out.extend_from_slice(MAP);
    out.extend_from_slice(&(selection.regions.len() as u32).to_be_bytes());
    let mut partial = 0;
    for (&region, mask) in &selection.regions {
        out.extend_from_slice(b"w\x08");
        out.extend_from_slice(&region.0.to_be_bytes());
        out.extend_from_slice(&region.1.to_be_bytes());
        if **mask == Mask::FULL {
            out.push(b'p');
        } else {
            ensure!(!mask.is_empty(), "Empty clipboard mask");
            out.extend_from_slice(if partial == 0 { SET } else { SET_REF });
            out.extend_from_slice(&(mask.len() as u16).to_be_bytes());
            out.extend_from_slice(if partial == 0 { ARRAY } else { ARRAY_REF });
            out.extend_from_slice(&16u32.to_be_bytes());
            for word in mask.0 {
                out.extend_from_slice(&word.to_be_bytes());
            }
            partial += 1;
        }
    }
    out.push(b'x');
    // Handles 0..12 describe the selection and map. A first partial
    // region adds three descriptors, then two objects per partial region.
    let world = if partial == 0 { 13 } else { 16 + 2 * partial };
    out.extend_from_slice(WORLD);
    out.extend_from_slice(b"L\0\x03poi");
    reference(&mut out, world + 1);
    out.extend_from_slice(b"L\0\x06region");
    reference(&mut out, world + 1);
    out.extend_from_slice(b"xp");
    for (index, layer) in [&layers.entities, &layers.poi, &layers.region]
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            out.extend_from_slice(FILE);
        } else {
            out.push(b's');
            reference(&mut out, world + 3);
        }
        let path = dunce::simplified(layer);
        let text = cesu8::to_java_cesu8(path.to_str().context("Path is not Unicode")?);
        out.push(b't');
        out.extend_from_slice(
            &u16::try_from(text.len())
                .context("Java path too long")?
                .to_be_bytes(),
        );
        out.extend_from_slice(&text);
        out.extend_from_slice(b"w\x02\0\\x");
    }
    ensure!(out.len() <= LIMIT, "Java selection exceeds 32 MiB");
    Ok(out)
}

fn format() -> Result<u32> {
    Ok(raw::register_format(FLAVOR)
        .context("Cannot register Java selection")?
        .get())
}

pub fn put(selection: &Selection, layers: &Layers) -> Result<()> {
    let bytes = encode(selection, layers)?;
    let format = format()?;
    let _guard = Guard::new_attempts(10).context("Clipboard is busy")?;
    // Java 2.9 requires exactly one flavor, so this explicit command
    // must be separate from the normal text and metadata clipboard.
    raw::set(format, &bytes).context("Cannot write Java selection")?;
    Ok(())
}

fn read() -> Result<Vec<u8>> {
    let format = format()?;
    let _guard = Guard::new_attempts(10).context("Clipboard is busy")?;
    let len = raw::size(format)
        .context("Copy chunks in MCA Selector 2.9 first")?
        .get();
    ensure!(len <= LIMIT, "Java selection exceeds 32 MiB");
    let mut bytes = vec![0; len];
    let n = raw::get(format, &mut bytes).context("Cannot read Java selection")?;
    bytes.truncate(n);
    Ok(bytes)
}

pub fn load() -> Result<Selection> {
    decode(&read()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    fn samples() -> Result<Vec<Selection>> {
        let mut samples = Vec::new();
        for csv in [
            "1;0\n-5;6\n",
            "0;0;0;0\n",
            "0;0;2;4\n0;0;0;0\n-1;1;-1;63\n1;-1\n-2;-3;-63;-95\n",
            "inverted\n1;1\n-1;-1;-1;-1\n0;0;0;2\n",
            "inverted\n",
        ] {
            samples.push(Selection::read(csv.as_bytes())?);
        }
        let mut many = Selection::default();
        for i in -256..256 {
            many.set(i * 32 + 31, 31 - i * 32, true);
        }
        samples.push(many);
        Ok(samples)
    }

    #[test]
    fn reference_handles_and_masks_round_trip() -> Result<()> {
        for selection in samples()? {
            let bytes = encode(&selection, &Layers::standard(Path::new(r"C:\Test World")))?;
            assert_eq!(decode(&bytes)?, selection);
            let start = bytes
                .windows(WORLD.len())
                .position(|part| part == WORLD)
                .unwrap();
            // Incoming paths are opaque, even when the final object is corrupt.
            let mut changed = bytes[..start + WORLD.len()].to_vec();
            changed.extend_from_slice(b"\0\xff");
            assert_eq!(decode(&changed)?, selection);
        }
        Ok(())
    }

    #[test]
    fn reject_malformed_masks_truncation_and_repeated_regions() -> Result<()> {
        let world = &Layers::standard(Path::new(r"C:\Test"));
        let input = Selection::read(&b"0;0;1;1\n"[..])?;
        let bytes = encode(&input, world)?;
        let size_at = ROOT.len() + 1 + MAP.len();
        let count_at = size_at + 4 + 10 + SET.len();
        let words_at = count_at + 2 + ARRAY.len();
        for i in 0..words_at + 4 + 128 {
            assert!(decode(&bytes[..i]).is_err(), "prefix {i}");
        }
        for i in [0, ROOT.len(), size_at, count_at, words_at, words_at + 4] {
            let mut corrupt = bytes.clone();
            corrupt[i] ^= 255;
            assert!(decode(&corrupt).is_err());
        }
        let mut full = encode(&Selection::read(&b"1;2\n2;3\n"[..])?, world)?;
        full.copy_within(size_at + 4..size_at + 15, size_at + 15);
        assert!(decode(&full).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Requires JDK 21 and MCA_SELECTOR_REFERENCE_JAR pointing to MCA Selector 2.9"]
    fn exchange_with_reference_release() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let samples = samples()?;
        let root = path.join("World Δ 世界 🌍");
        for (i, selection) in samples.iter().enumerate() {
            selection.write(fs::File::create(path.join(format!("{i}.csv")))?)?;
            fs::write(
                path.join(format!("{i}.rust.bin")),
                encode(
                    selection,
                    &if i == 0 {
                        Layers {
                            region: root.join("external terrain"),
                            poi: path.join("POI data"),
                            entities: path.join("extra mobs"),
                        }
                    } else {
                        Layers::standard(&root)
                    },
                )?,
            )?;
        }
        // The Windows JDK launcher can transcode command-line arguments.
        fs::write(path.join("expected-path.txt"), root.to_str().unwrap())?;
        let status = Command::new("java")
            .arg("--add-exports=java.desktop/sun.awt.datatransfer=ALL-UNNAMED")
            .arg("-cp")
            .arg(std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Missing reference JAR")?)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/ClipboardOracle.java"))
            .arg(path)
            .arg(FLAVOR)
            .arg(samples.len().to_string())
            .arg(format()?.to_string())
            .status()?;
        ensure!(status.success(), "Java clipboard oracle failed");
        for (i, selection) in samples.iter().enumerate() {
            let java = fs::read(path.join(format!("{i}.java.bin")))?;
            assert_eq!(&decode(&java)?, selection, "Java to Rust {i}");
            let csv = fs::read(path.join(format!("{i}.java.csv")))?;
            assert_eq!(&Selection::read(&csv[..])?, selection, "Rust to Java {i}");
        }
        Ok(())
    }
}
