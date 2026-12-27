//! In-process tile timings, with one reader per renderer and no reused tiles.
//! Compare RGBA output after each pair, including warmups.
use anyhow::{Context, Result, ensure};
use mca_selector::{
    fixture,
    selection::{Mask, Region, Selection},
    tiles::{Display, PreviewSession, Tiles, VerticalView},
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

    fn render(&mut self, request: impl std::fmt::Display) -> Result<f64> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}")?;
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

fn measure(tiles: &mut Tiles, stride: usize, session: &PreviewSession) -> Result<(f64, Vec<u8>)> {
    tiles.clear(&Selection {
        inverted: true,
        ..Selection::default()
    })?;
    let start = Instant::now();
    let (image, errors) = tiles.preview_tracked(Region(0, 0), None, stride, session)?;
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    ensure!(errors.is_none(), "Incomplete preview {errors:?}");
    Ok((elapsed, image.pixels))
}

fn world(dir: &Path) -> Result<std::path::PathBuf> {
    let root = dir.join("world");
    if let Some(input) = env::var_os("MCA_SELECTOR_TILE_REGION") {
        let dir = root.join("region");
        fs::create_dir_all(&dir)?;
        fs::copy(input, dir.join("r.0.0.mca")).context("copying standalone region fixture")?;
    } else {
        fixture::generate(&root, 1, true)?;
    }
    Ok(root)
}

#[test]
#[ignore = "Requires the Java 2.9 reference JAR, JavaFX modules and a JDK"]
fn compare_desktop_tiles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = world(tmp.path())?;
    let mut tiles = Tiles::open(&root, &tmp.path().join("cache"), Display::default())?;
    let session = PreviewSession::default();
    let mut java = Oracle::start(tmp.path())?;
    let mut failures = 0;
    for stride in [1, 2, 4, 8, 16] {
        let mut timings = [[0.0; 5]; 2];
        for n in 0..7 {
            let (java_ms, (rust_ms, pixels)) = if n % 2 == 0 {
                (java.render(stride)?, measure(&mut tiles, stride, &session)?)
            } else {
                let rust = measure(&mut tiles, stride, &session)?;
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

// Warm the source regions on both sides. Each sample still requires a new
// image. Include Rust's SQLite insertion and exclude both pixel comparisons.
#[test]
#[ignore = "Requires the Java 2.9 reference JAR, JavaFX modules and a JDK"]
fn compare_height_switches() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = world(tmp.path())?;
    let mut java = Oracle::start(tmp.path())?;
    let session = PreviewSession::default();
    session.rows.focus_sources(&[(Region(0, 0), Mask::FULL)]);
    let streamed = PreviewSession::default();
    let views = [
        ("below", 319, VerticalView::Below(319)),
        ("layer", 52, VerticalView::Layer(52)),
        ("caves", 63, VerticalView::Caves(63)),
        ("below", 56, VerticalView::Below(56)),
    ];
    let mut timings = [[[0.; 9]; 3]; 4];
    let mut turns = 0;
    for n in 0..12 {
        for (index, (mode, height, view)) in views.into_iter().enumerate() {
            let mut tiles = Tiles::open(
                &root,
                &tmp.path().join("cache"),
                Display {
                    view,
                    ..Display::default()
                },
            )?;
            let mut outputs = [Vec::new(), Vec::new(), Vec::new()];
            for offset in 0..3 {
                let i = (turns + offset) % 3;
                let (ms, pixels) = match i {
                    0 => measure(&mut tiles, 1, &session)?,
                    1 => measure(&mut tiles, 1, &streamed)?,
                    _ => (
                        java.render(format_args!("1 {mode} {height}"))?,
                        fs::read(tmp.path().join("reference.rgba"))?,
                    ),
                };
                outputs[i] = pixels;
                if n >= 3 {
                    timings[index][i][n - 3] = ms;
                }
            }
            turns += 1;
            ensure!(
                outputs[0] == outputs[1],
                "Prepared and streamed pixels differ for {view:?}"
            );
            let mismatches = outputs[0]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(outputs[2].as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            ensure!(
                outputs[0].len() == outputs[2].len() && mismatches == 0,
                "{view:?} differs from Java by {mismatches} pixels"
            );
        }
    }
    for ((_, _, view), mut samples) in views.into_iter().zip(timings) {
        for row in &mut samples {
            row.sort_by(f64::total_cmp);
        }
        let [prepared, streamed, java] = samples;
        println!(
            "{view:?} medians in ms, Rust prepared {:.3}, Rust streamed {:.3}, Java prepared {:.3}",
            prepared[4], streamed[4], java[4]
        );
    }
    Ok(())
}
