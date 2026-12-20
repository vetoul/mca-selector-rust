//! In-process tile timings, with one reader per renderer and no reused tiles.
//! Compare RGBA output after each pair, including warmups.
use anyhow::{Context, Result, ensure};
use mca_selector::{
    fixture,
    selection::{Region, Selection},
    tiles::{Display, Tiles},
};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    time::Instant,
};

struct Oracle {
    child: Child,
    reply: BufReader<ChildStdout>,
}

impl Oracle {
    fn start(dir: &Path) -> Result<Self> {
        let jar = fs::canonicalize(env::var("MCA_SELECTOR_REFERENCE_JAR")?)?;
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/TileOracle.java");
        let mut child = Command::new("java")
            .current_dir(dir)
            .arg(format!("-Duser.home={}", dir.display()))
            .args([
                "--module-path",
                &env::var("MCA_SELECTOR_JAVAFX_PATH")?,
                "--add-modules",
                "javafx.controls,javafx.swing",
                "-cp",
            ])
            .arg(jar)
            .arg(helper)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let reply = BufReader::new(child.stdout.take().unwrap());
        Ok(Self { child, reply })
    }

    fn render(&mut self, stride: usize) -> Result<f64> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{stride}")?;
        let mut line = String::new();
        loop {
            line.clear();
            ensure!(
                self.reply.read_line(&mut line)? != 0,
                "Java tile generator exited unexpectedly"
            );
            if let Some(nanos) = line.trim().strip_prefix("TILE ") {
                return Ok(nanos.parse::<f64>()? / 1_000_000.);
            }
        }
    }
}

impl Drop for Oracle {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

fn measure(tiles: &mut Tiles, stride: usize) -> Result<(f64, Vec<u8>)> {
    tiles.clear(&Selection {
        inverted: true,
        ..Selection::default()
    })?;
    let start = Instant::now();
    let (image, errors) = tiles.preview_at(Region(0, 0), None, stride)?;
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    ensure!(errors.is_none(), "Incomplete preview {errors:?}");
    Ok((elapsed, image.pixels))
}

#[test]
#[ignore = "Requires the Java 2.9 reference JAR, JavaFX modules and a JDK"]
fn compare_desktop_tiles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("world");
    if let Some(input) = env::var_os("MCA_SELECTOR_TILE_REGION") {
        let dir = root.join("region");
        fs::create_dir_all(&dir)?;
        fs::copy(input, dir.join("r.0.0.mca")).context("copying standalone region fixture")?;
    } else {
        fixture::generate(&root, 1, true)?;
    }
    let mut tiles = Tiles::open(&root, &tmp.path().join("cache"), Display::default())?;
    let mut java = Oracle::start(tmp.path())?;
    let mut failures = 0;
    for stride in [1, 2, 4, 8, 16] {
        let mut timings = [[0.0; 5]; 2];
        for n in 0..7 {
            let (java_ms, (rust_ms, pixels)) = if n % 2 == 0 {
                (java.render(stride)?, measure(&mut tiles, stride)?)
            } else {
                let rust = measure(&mut tiles, stride)?;
                (java.render(stride)?, rust)
            };
            let reference = fs::read(tmp.path().join("reference.rgba"))?;
            ensure!(reference.len() == pixels.len());
            let mismatches = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(reference.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            if mismatches > 0 {
                let i = pixels
                    .iter()
                    .zip(&reference)
                    .position(|(a, b)| a != b)
                    .unwrap()
                    / 4;
                let side = 512 / stride;
                println!(
                    "stride {stride} {mismatches} mismatches, first ({},{}) rust {:?} java {:?}",
                    i % side,
                    i / side,
                    &pixels[i * 4..i * 4 + 4],
                    &reference[i * 4..i * 4 + 4]
                );
                failures += 1;
                break;
            }
            if n >= 2 {
                timings[0][n - 2] = rust_ms;
                timings[1][n - 2] = java_ms;
            }
        }
        for row in &mut timings {
            row.sort_by(f64::total_cmp);
        }
        let [rust, java] = timings;
        if java[2] > 0. {
            println!(
                "stride={stride} median Rust {:.2} ms Java {:.2} ms speedup {:.2}x",
                rust[2],
                java[2],
                java[2] / rust[2]
            );
        }
    }
    ensure!(failures == 0, "Mismatched pixels at {failures} zoom levels");
    Ok(())
}
