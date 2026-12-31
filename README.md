# MCA Selector

A native Windows map editor for **Minecraft Java Edition**. Find chunks on a terrain map, filter them by block, biome or activity, and export a selection or save an edited copy of your world.

**[Download v0.1.0 for Windows x64](https://github.com/vetoul/mca-selector-rust/releases/download/v0.1.0/MCA-Selector-Windows-x64.zip)** · [Release notes](https://github.com/vetoul/mca-selector-rust/releases/tag/v0.1.0) · [User guide](docs/desktop.md)

> [!IMPORTANT]
> Close Minecraft or the server and work on a copy. Keep an untouched backup. In v0.1.0, [check paste limits and destination data](docs/cli.md#check-older-edits), specify both ends of vertical paste ranges and avoid `ForceBlend` in tall custom dimensions.

## Try it

1. Extract the ZIP and open **MCA Selector.exe**.
2. Choose **Try sample world** to explore a locally generated map.
3. Drag to select chunks, or run the default `InhabitedTime < 1200` filter to find less-visited chunks. Choose **Save PNG** to export a map.

## Documentation

[Map and shortcuts](docs/desktop.md) · [Command line](docs/cli.md) · [Scripts](docs/scripting.md) · [Known limitations](docs/testing.md#known-limitations)

[Build from source](docs/development.md) · [Benchmarks](docs/benchmarks.md) · [Testing](docs/testing.md)

Each download includes guides for that version. [Report a bug](https://github.com/vetoul/mca-selector-rust/issues/new?template=bug.yml) with steps to reproduce it. Pull requests are welcome.

An independent Rust rewrite of [Querz’s MCA Selector](https://github.com/Querz/mcaselector), built with GPUI, wgpu, Rayon, SQLite and [conic-worldmap](https://github.com/conic-apps/conic-worldmap).
[MIT license](LICENSE) · [Credits and third-party notices](docs/credits.md)
