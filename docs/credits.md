[MCA Selector](../README.md)

# Credits and third-party notices

This project is licensed under the [MIT license](../LICENSE). It is independent of Mojang, Microsoft and the upstream maintainers.

## MCA Selector

[Querz/MCA Selector](https://github.com/Querz/mcaselector) supplies the reference behavior, formats and color mapping data, numeric block and biome registries, versioned heightmap tables and the [19 language files](https://github.com/Querz/mcaselector/tree/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/lang) in `rust/data/lang`. Thanks to the [upstream translation contributors](https://github.com/Querz/mcaselector/wiki/Translation).

Rebuild the generated tables with `python scripts/legacy.py PATH_TO_JAVA_CHECKOUT` and `python scripts/heightmaps.py PATH_TO_JAVA_CHECKOUT` from tag 2.9.

## conic-worldmap

[Broken-Deer's conic-worldmap](https://github.com/conic-apps/conic-worldmap) supplies the rendering core and mappings. Our [fork](https://github.com/vetoul/conic-worldmap/tree/mca-selector-streaming) adds streaming NBT input in physical file order, vertical views, multi-resolution sampling, parser limits, compact and padded palette decoding, 1.13–1.14 integer biome columns, custom-height grids, [12-bit legacy IDs](https://github.com/conic-apps/conic-worldmap/pull/6), [Java modified UTF-8](https://github.com/conic-apps/conic-worldmap/pull/7), [opaque black terrain](https://github.com/conic-apps/conic-worldmap/pull/8) and cache fixes.

## Clipboard and licenses

Windows clipboard access uses [clipboard-win](https://github.com/DoumanAsh/clipboard-win/tree/a71229f8eab05000491982a0e6b4b3e66b3e0c6c) under the [Boost Software License](../licenses/BSL-1.0.txt). See the [Querz](../licenses/mca-selector.txt) and [Conic](../licenses/conic-worldmap.txt) MIT notices. The package includes third-party dependency notices.
