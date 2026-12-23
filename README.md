# MCA Selector

A native Windows map editor for **Minecraft Java Edition**. Find chunks on a terrain map, filter them by block, biome or activity, and export a selection or save an edited copy of your world.

**[Download Preview 20 for Windows x64](https://github.com/vetoul/mca-selector-rust/releases/download/v0.1.0-preview.20/MCA-Selector-Windows-x64.zip)** · [Release notes](https://github.com/vetoul/mca-selector-rust/releases/tag/v0.1.0-preview.20) · [User guide](docs/desktop.md)

> [!IMPORTANT]
> Close Minecraft or the server and edit a copy. **Preview 20** requires lowercase biome names. Avoid block replacement and height repair on 1.13.x and older worlds, and `DeleteStructureReference` on worlds with custom structures. [Recovery guide](docs/cli.md#field-changes-and-compaction).

## Try it

1. Extract the ZIP and open **MCA Selector.exe**.
2. Choose **Try sample world** to explore a locally generated map.
3. Drag to select chunks, or run the default `InhabitedTime < 1200` filter to find less-visited chunks. Choose **Save PNG** to export a map.

## Documentation

[Map and shortcuts](docs/desktop.md) · [Command line](docs/cli.md) · [Scripts](docs/scripting.md) · [Known limitations](docs/testing.md#known-limitations)

[Build from source](docs/development.md) · [Benchmarks](docs/benchmarks.md) · [Testing](docs/testing.md)

The guides track the current source. Each Windows download includes documentation for that build.

An independent Rust rewrite of [Querz’s MCA Selector](https://github.com/Querz/mcaselector), built with GPUI, wgpu, Rayon, SQLite and [conic-worldmap](https://github.com/conic-apps/conic-worldmap).
[MIT license](LICENSE) · [Credits and third-party notices](docs/credits.md)
