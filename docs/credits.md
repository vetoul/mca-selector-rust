[MCA Selector](../README.md)

# Credits and third-party notices

This project is licensed under the [MIT license](../LICENSE). It is independent of Mojang, Microsoft and the upstream maintainers.

The optional [game-format check](testing.md#block-edits-and-minecraft-compatibility) runs against a locally installed copy of Mojang’s Minecraft Java Edition. No game binaries, libraries or assets are distributed with the editor. For named signs and other mounted blocks we consulted [PrismarineJS’s Java 1.20 block states](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.20/blocks.json) and the [Minecraft Wiki’s hanging sign reference](https://minecraft.wiki/w/Hanging_Sign#Block_states).

## MCA Selector

[Querz/MCA Selector](https://github.com/Querz/mcaselector) supplies the reference behavior, formats and color mapping data, numeric block and biome registries, versioned heightmap tables and the [19 language files](https://github.com/Querz/mcaselector/tree/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/lang) in `rust/data/lang`. The importer also uses [five additional region defragmentation labels](https://github.com/Querz/mcaselector/tree/399704b5be04946f715aee350326d452d9741778/src/main/resources/lang) from the same MIT-licensed project in `rust/data/translation_additions.tsv`. Thanks to the [upstream translation contributors](https://github.com/Querz/mcaselector/wiki/Translation).

Structure matching and the marker menu use the [Java 2.9 structure registry](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/mapping/registry/structures.json) in `rust/data/structures.json` under the [upstream MIT license](../licenses/mca-selector.txt). The editor draws its own markers.

The entity filter uses [Querz’s 2.9 entity list](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/mapping/registry/entities.json) in `rust/data/entities.json` under the same MIT license. The block and biome filters share the editor’s existing heightmap, legacy and biome tables.

The status filter uses the [2.9 generation stage names](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/resources/mapping/registry/status.json) plus `noise_biomes` and `terrain` for newer chunks.

Rebuild the generated tables with `python scripts/legacy.py PATH_TO_JAVA_CHECKOUT` and `python scripts/heightmaps.py PATH_TO_JAVA_CHECKOUT` from tag 2.9. The heightmap generator includes corrections for the [26.3 motion tags](https://www.minecraft.net/en-us/article/minecraft-26-3-snapshot-1), compact block states and the 25 new blocks in [26.4](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-4). We checked snapshot boundaries against [misode’s version metadata](https://github.com/misode/mcmeta/tree/summary/versions) and [block registry snapshots](https://github.com/misode/mcmeta/tree/26.4-snapshot-7-registries/block). The game-format test verifies height rules with Minecraft’s own predicates.

We use PrismarineJS’s [1.12 block names](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.12/blocks.json) and [legacy block registry](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/common/legacy.json) to generate `legacy_aliases.txt` under the [MIT license](../licenses/minecraft-data.txt). To rebuild both numeric block tables, run `python scripts/legacy.py PATH_TO_JAVA_CHECKOUT --original PATH_TO_BLOCKS_JSON PATH_TO_LEGACY_JSON` with these two files. The registry also provides a cross-check for double slabs and flower pots.

For numeric biome arrays we checked the 1.12.2 names against the [Minecraft Wiki’s table of biome renames](https://minecraft.wiki/w/The_Flattening#Biome_IDs), the [pre-1.13 biome IDs](https://minecraft.wiki/w/Biome/IDs_before_1.13) and [PrismarineJS’s numeric registry](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.12/biomes.json).

We used the following format references for pre-1.13 block entities. The editor uses its own Rust implementation.

- For older flower pots, we checked the metadata against the [Minecraft Wiki’s pre-flattening values](https://minecraft.wiki/w/Java_Edition_pre-flattening_data_values) and the item IDs and damage values against [ViaVersion’s FlowerPotHandler](https://github.com/ViaVersion/ViaVersion/blob/29e220a50601045ce8d43828e24913b4c00a47d1/common/src/main/java/com/viaversion/viaversion/protocols/v1_12_2to1_13/provider/blockentities/FlowerPotHandler.java).
- For numeric sign and furnace aliases we checked the [1.12](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.12/blocks.json), [1.13](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.13/blocks.json) and [1.14.4](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/1.14.4/blocks.json) block names against the legacy registry. The [sign rotation table](https://minecraft.wiki/w/Oak_Wall_Sign#Block_states) describes the sixteen standing directions.
- For heads we checked the item variants and mounting directions against the same PrismarineJS registry and the block entity fields against [ViaVersion’s SkullHandler](https://github.com/ViaVersion/ViaVersion/blob/29e220a50601045ce8d43828e24913b4c00a47d1/common/src/main/java/com/viaversion/viaversion/protocols/v1_12_2to1_13/provider/blockentities/SkullHandler.java).
- For banners we compared PrismarineJS item 425 and block IDs 176 and 177 with [ViaVersion’s BannerHandler](https://github.com/ViaVersion/ViaVersion/blob/29e220a50601045ce8d43828e24913b4c00a47d1/common/src/main/java/com/viaversion/viaversion/protocols/v1_12_2to1_13/provider/blockentities/BannerHandler.java) and the [block entity format history](https://minecraft.wiki/w/Block_entity_format#History).
- For beds we checked the [17w15a change](https://minecraft.wiki/w/Java_Edition_17w15a), the [per-half color tag](https://minecraft.wiki/w/Java_Edition_1.12#Blocks), [ViaVersion’s BedHandler](https://github.com/ViaVersion/ViaVersion/blob/29e220a50601045ce8d43828e24913b4c00a47d1/common/src/main/java/com/viaversion/viaversion/protocols/v1_12_2to1_13/provider/blockentities/BedHandler.java) and PrismarineJS item 355.

## conic-worldmap

[Broken-Deer's conic-worldmap](https://github.com/conic-apps/conic-worldmap) supplies the rendering core and mappings. Our [fork](https://github.com/vetoul/conic-worldmap/tree/4d816af9439532a10b2677807926900d2cc6ff29) adds support for the editor’s map views and several world formats. For 1.17 chunks, it uses the terrain bounds or saved surface heights to locate shifted terrain, including chunks without biome data.

* The renderer streams terrain in file order, reads only the NBT fields it needs and reports errors per chunk. It [borrows NBT text and packed arrays](https://github.com/vetoul/conic-worldmap/commit/0ac241f4c21f252dcd974b00f281b357ebc0c1be), handles uniform sections and [skips transparent roofs and reuses biome colors](https://github.com/vetoul/conic-worldmap/commit/da9c7d2d68eb603f4c026ebb3b1703d22b8c58d0) when drawing the map.
* The renderer [blends water while reading each column](https://github.com/vetoul/conic-worldmap/commit/33e5c04029191256f15506a84e1f8e86e608ec9d) and [shades each row in place](https://github.com/vetoul/conic-worldmap/commit/57adf1763e3be713579f112365867ca7717e1341). Each zoom level uses its own neighboring heights. The renderer combines slope and altitude before rounding the color adjustment.
* At high zoom, the renderer [skips rows of transparent blocks](https://github.com/vetoul/conic-worldmap/commit/4d862fa0431cb0c833948fdf55cea34b8cb34c49). It also [skips packed air](https://github.com/vetoul/conic-worldmap/commit/04006afef20b7f7566c0a221ff9e47de6f19d520) when verifying custom heightmaps. [Numeric color lookups](https://github.com/vetoul/conic-worldmap/commit/431b83217807791d998e84ff0b5554b0630e5877) cover 12-bit block IDs and their metadata in older saves.
* Map views use multi-resolution sampling, vertical slices, cave shading, [reusable terrain and palette data](https://github.com/vetoul/conic-worldmap/commit/919e5ff820709a32507d44aea5fbcdaecfabf6c6) and [opaque black terrain](https://github.com/conic-apps/conic-worldmap/pull/8).
* Format support includes [compact and padded block indices](https://github.com/conic-apps/conic-worldmap/pull/3) after palette changes, [12-bit legacy IDs](https://github.com/conic-apps/conic-worldmap/pull/6), [Java modified UTF-8](https://github.com/conic-apps/conic-worldmap/pull/7), 1.13–1.14 integer biome columns, [shifted 1.17 biome grids](https://github.com/vetoul/conic-worldmap/commit/0a67eb063d469e3463b3538c28582dd29d1d6773) and [early 1.18 section palettes](https://github.com/vetoul/conic-worldmap/commit/d16a341fa7b758637de86e2bea019c70d74a109f).
* For numeric block IDs, we checked the original mapping against the PrismarineJS registry above. We used local 1.12.2 models and textures to measure missing colors, distinguish light blue from blue and check the top faces of six wood species. The [mapping compiler fix](https://github.com/conic-apps/conic-worldmap/pull/9) keeps the embedded table reproducible on Windows.
* The mappings handle pending 26.4 biome upgrades, [compact default colors and Ice Caves tints](https://github.com/vetoul/conic-worldmap/blob/da9c7d2d68eb603f4c026ebb3b1703d22b8c58d0/data/mapping/README.md).

## GPUI

The desktop uses [GPUI 0.3.0](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9) by Zed Industries under the Apache License 2.0. Our [GPUI fork](https://github.com/vetoul/gpui/commit/e8184d441357747f006ff76786db94cbf7cac189) adds per-image sampling so terrain can show sharp block edges while controls keep their standard filtering. It also includes two upstream Windows fixes to [release native windows during shutdown](https://github.com/zed-industries/gpui/pull/528) and [keep WinRT available across application restarts](https://github.com/zed-industries/gpui/pull/491). The Windows build uses the Direct3D 11 renderer. The ZIP includes GPUI’s license and copyright notice.

## AccessKit

GPUI uses the published [AccessKit](https://github.com/AccessKit/accesskit/tree/c88605b96d04431f9c3c792464a0f2f253480e94) crates for Windows accessibility. The package includes AccessKit’s MIT and Apache 2.0 licenses and Chromium notice in `THIRD-PARTY.txt`.

## Web colors

The headless Groovy adapter uses the named color values from [svgtypes 0.16.2](https://docs.rs/crate/svgtypes/0.16.2/source/src/colors.rs), copyright 2021 the SVG Types Authors. The table was reformatted for Groovy with the alpha channel last. The project offers Apache 2.0 or MIT terms. The Windows package includes both license texts in `THIRD-PARTY.txt`.

## Clipboard and licenses

Windows clipboard access uses [clipboard-win](https://github.com/DoumanAsh/clipboard-win/tree/a71229f8eab05000491982a0e6b4b3e66b3e0c6c) under the [Boost Software License](../licenses/BSL-1.0.txt). See the [Querz](../licenses/mca-selector.txt) and [Conic](../licenses/conic-worldmap.txt) MIT notices. The package includes third-party dependency notices.
