# MCA Selector

Independent native Rust implementation of [Querz/MCA Selector](https://github.com/Querz/mcaselector). This project is in development. Work only with disposable copies of worlds and keep backups.

The Windows desktop app uses GPUI, wgpu, Rayon and SQLite. Terrain rendering uses a [fork of conic-worldmap](https://github.com/vetoul/conic-worldmap) with a fix for unbounded empty region entries. The renderer incorporates MCA Selector's color mappings. See [Querz's MIT notice](licenses/mca-selector.txt) and [Broken-Deer's MIT notice](licenses/conic-worldmap.txt).

Build with stable Rust and the Windows MSVC toolchain using `cargo build --release`. The Cargo package is `mca-selector`. The Windows display name is **MCA Selector**.
