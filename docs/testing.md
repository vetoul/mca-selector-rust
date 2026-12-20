[MCA Selector](../README.md)

# Testing and compatibility

## Known limitations

Independent checks include Java 2.9 CSV comparisons, cross-codec reads, renderer pixel comparisons, malformed regions, external records, staged outputs and cross-dimension preservation. The executable is a preview. Known gaps include cross-boundary structures outside the selection, Groovy scripts tied to Java desktop state, some older block and biome mappings, complete localization and broad real-save testing. Do not use it as the only copy of a world.

## Desktop workflows

To verify both filter outputs, generate a fixture with `-m fixture --side 4 --terrain -o Isles`. Open it and use the default `InhabitedTime < 1200` filter with radius zero and **Search inside selection** off. Choose **Export matches** and **Save copy without matches** with separate new paths. Run `python scripts/validate_filter_outputs.py Isles EXPORTED_PATH TRIMMED_PATH`. The script verifies the 1,634 matches, the 14,750 retained chunks, the original compressed bytes and timestamps, and the copied level metadata.

To check the field editor, generate a new fixture with `-m fixture --side 1 --terrain -o GuiFields`. Run the default filter with radius zero on the entire fixture, then open **Tools → Edit fields**. Set InhabitedTime to 1200 and add LastUpdate with value 56789. Choose **Use fields**, then **Save edited copy** to a new folder. Run `python scripts/validate_field_output.py GuiFields EDITED_PATH` with nbtlib and NumPy. It checks both long values on 85 selected chunks, the other tags, all 939 untouched payloads, timestamps and level.dat.

Run `cargo test --release --locked --test tags` to exercise the single-chunk editor. The tests read the serialized bytes back from an edited copy and check the original region byte for byte. They cover named roots, Unicode renames, moving tags between compounds, dragging or swapping list entries and deleting the last element of a typed list.

## Terrain and overlays

The Cargo suite checks malformed compression, invalid NBT and missing external payloads at all five terrain resolutions. It verifies that only unreadable slots get a red cross, that SQLite receives no partial tiles and that PNG export fails without publishing a file. Run `cargo test --release --locked --test render` to repeat these checks.

The Cargo suite uses synthetic fixtures. For an independent check with the [FastAnvil 1.19.4 fixture](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.19.4.mca), install Python 3.10+, NumPy and nbtlib 2.0.4, then run `python scripts/validate_anvil.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_1.19.4.mca`. The script checks the fixture digest, operates on temporary copies and verifies the saved blocks and properties, untouched chunks, timestamps, heightmap idempotence, structure references and all nine start positions. It also checks 288 structure pieces, six entrances and 44 references in a partial underground transfer.

Use `scripts/OverlayOracle.java` to compare sums against unmodified 2.9 on a terrain-only test fixture. With a JDK, the 2.9 JAR and JavaFX on Windows, run the following from the checkout. Use the same JavaFX module path as the image benchmarks.

```powershell
javac -cp mcaselector-2.9.jar -d target scripts/OverlayOracle.java
java --module-path $mods --add-modules javafx.controls,javafx.swing -cp "mcaselector-2.9.jar;target" OverlayOracle "target/package/MCA Selector/mca-selector-cli.exe" "TerrainFixture"
```

This samples every seventh region slot. All ten totals agree for 2,352 island chunks. On the pinned 1.19.4 fixture, nine agree and Java skips 4,096 deepslate blocks in a single-entry palette without packed data. The oracle reports that exception only for the pinned SHA-256 and the exact known totals. The independent Python verifier checks all 847,495 matching blocks in those 96 chunks. With [upstream change #641](https://github.com/Querz/mcaselector/pull/641) all ten match. These correctness comparisons are separate from performance testing.

## Imports and split worlds

Run `python scripts/validate_list_types.py PATH_TO_CLI` with nbtlib to check empty list types after vertical imports. It tests reordered sections, matching structure pieces under different spellings, entities, POI, missing source layers and imports into an empty chunk. A separate case combines section deletion with block replacement and checks the surviving block entities, ticks and POI records. All inputs are generated in temporary folders and compared byte for byte after each operation.

The [MCWorldLib sample](https://github.com/MestreLion/mcworldlib/tree/f9d8970049e4894487d5711a94c29e63eabefbbc/data/New%20World) provides six terrain regions with matching entity files. Run `python scripts/validate_mcworldlib.py PATH_TO_CLI "PATH_TO_DATA/New World" --jar PATH_TO_MCA_SELECTOR_2.9.jar`. This checks all 12 Git blob IDs before using temporary copies. Both filters find the same 201 entity-bearing chunks. Rust imports 1,967 terrain chunks and 395 entities at offsets (0, 0) and (35, −33). The script checks timestamps, terrain, fresh IDs, translated positions and the remaining entity tags. The [GPL v3 fixture](https://github.com/MestreLion/mcworldlib/blob/f9d8970049e4894487d5711a94c29e63eabefbbc/LICENSE) is a test input and is excluded from the distribution.

The same sample has 41 sections that retain five or six bits per block after a palette change. An independent reader checks 2,686,976 block states in their chunks, the overlay total of 450,057 stone blocks, all replacements and the unchanged records outside the selection.

Add `--javafx MODULE_PATH` and install Pillow to compare eight 1,536 × 1,024 PNGs with Java 2.9. The surface, entity overlay, layer at Y=61, caves below Y=96, height limit at Y=62 and three shading variations match in all four channels. These checks include selected slots outside the generated terrain.

Two additional heatmaps compare stone and diamond ore. The independent counts are 17,622,689 and 3,669 respectively. With an empty cache, [Java 2.9](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/java/net/querz/mcaselector/io/job/SelectionImageExporter.java#L80-L106) passes raw render arrays to the overlay reader, which expects typed NBT. The script generates Java’s zoom 1 terrain cache first so the reader loads the typed arrays. Both heatmaps then agree with Rust on every pixel. These comparisons are excluded from the timing table.

Run `python scripts/validate_transfers.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` to check nested targets, passenger positions, equipment and compasses on temporary saves. The verifier builds expected NBT separately from each tool's output. It also checks direct Rust imports from a Nether region folder into a nested custom dimension at offsets of zero and two chunks. It verifies the dimension names on compass targets and entity memories, the copy scope and the original region bytes. It also checks fresh UUIDs for a vehicle and passenger at two offsets, an unchanged player ID and a leash. Java 2.9 leaves the leash targeting the source entity in these fixtures.

Run `python scripts/validate_layers.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` with nbtlib and NumPy to check entity filtering, byte-for-byte export of three separate region files and a standalone script that reads and writes across all three layers. The script runs in Rust and Java on separate temporary copies. The verifier checks every tag and its type, including typed empty lists. It also checks that the Rust writer preserves all three root names. The Rust integration tests also exercise alternate import paths, overlays, map export, cache isolation and rollback on conflicts.

For a Windows clipboard format check, set `$env:MCA_SELECTOR_REFERENCE_JAR` to the absolute path of the 2.9 JAR and run `cargo test --release --locked --bin mca-selector java_clipboard:: -- --include-ignored --nocapture` with a JDK. The test uses the JDK's Windows transfer implementation in memory and checks the registered format, six selections in both directions and Unicode paths. It does not read or write your live clipboard. Java is only used by this optional test.

## Filters and versioned data

Run `python scripts/validate_filters.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` for 26 queries covering the Java filter fields and a nested expression. The script generates 1,024 chunks with independent entity files, player records and a selection CSV. Rust matched the expected coordinates in every case. Java 2.9 matched 25. For `xPos >= 8` Java 2.9 stops at the first nonmatching column and omits 768 chunks. The [newer upstream code](https://github.com/Querz/mcaselector/blob/4ff128860c8c51b5c8f267ae0b23920229a10418/src/main/java/net/querz/mcaselector/filter/filters/XPosFilter.java#L27-L39) checks all 32 columns. The validator reports this one specific 2.9 discrepancy and fails on any other mismatch.

Run `python scripts/validate_biomes.py PATH_TO_CLI REGISTRY_FOLDER --jar PATH_TO_MCA_SELECTOR_2.9.jar` to check numeric biome changes. Save the three registry JSON files from misode/mcmeta as [1.18-registries.json](https://github.com/misode/mcmeta/blob/1.18-registries/worldgen/biome/data.json), [1.19.4-registries.json](https://github.com/misode/mcmeta/blob/1.19.4-registries/worldgen/biome/data.json) and [1.21.4-registries.json](https://github.com/misode/mcmeta/blob/1.21.4-registries/worldgen/biome/data.json). The verifier checks the Git blob IDs and compares each written name with that release’s registry. It also checks all unrelated tags, timestamps, re-selection and two unsupported IDs on synthetic data. The optional jar comparison changes a separate copy. The [PaperMC converter for 2838](https://github.com/PaperMC/DataConverter/blob/master/src/main/java/ca/spottedleaf/dataconverter/minecraft/versions/V2838.java) served as a cross-check for the rename behavior.

Run `python scripts/validate_blending.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` to compare 40 generated chunks across ten versions. The checks cover missing, empty and outlying sections, existing metadata and both boundaries of the 4317–4323 workaround.

Run `python scripts/validate_lighting.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` for 27 generated chunks including stale and missing lighting flags. Java and Rust select the same six chunks. The script independently verifies normal changes, forced changes, lighting removal, all unrelated tags, timestamps and the original file.

For the generated 1.12.2 fixture, run `python scripts/validate_legacy.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_MCA_SELECTOR_2.9.jar` with the same Python dependencies. It checks 65,536 block states, all timestamps, unselected payloads, numeric biome changes and four selection queries against the Java CLI. Omit the JAR for a Rust-only check.

Run `python scripts/validate_legacy_states.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_SOURCE PATH_TO_LEGACY_JSON --jar PATH_TO_MCA_SELECTOR_2.9.jar` with the [2.9 checkout](https://github.com/Querz/mcaselector/tree/88884a9b41dc834189eb90a872388fb226d77985) and [PrismarineJS's MIT-licensed legacy registry](https://github.com/PrismarineJS/minecraft-data/blob/0472b895985a7be903a86dfd8ce814c1edb8d8d2/data/pc/common/legacy.json). The independent registry is a test input. Its JSON is not bundled. The test checks both Git blob IDs and 223 additional mappings, counts and replaces 905,216 blocks and compares 221 controls with the same low ID bytes and nonzero `Add` nibbles. The check includes every double slab in the registry. A separate fixture distinguishes plain, chiseled, cut and smooth sandstone in both colors. It also checks that overlapping rules leave no output.

## Images and scripts

With Pillow 10 or newer installed, use `python scripts/validate_overlays.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar --javafx $mods` to compare decoded RGBA pixels across full and sparse selections, a reversed hue range, and a slice above the terrain.

Use `python scripts/validate_script_tags.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` for five more filters and a change script on 512 selected chunks. The [upstream custom-filter tutorial](https://github.com/Querz/mcaselector/wiki/Custom-Filter-Tutorial) describes the palette lookup. The script verifies both versions against the expected selection and all 1,024 typed chunk trees.

Run `python scripts/validate_groovy.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` with a trusted jar to exercise the optional runtime. The verifier creates its own temporary scripts and worlds. It checks shared state, imports, three NBT layers, an overlay sum, a region gate and late failures.

Run `python scripts/validate_scripts.py "target/package/MCA Selector/mca-selector-cli.exe" PATH_TO_MCA_SELECTOR_2.9.jar` for six inline filters, file-based filtering, typed NBT edits, unselected payload checks and a scripted image comparison on generated data. A four-region fixture also verifies 512 selected chunks, 1,024 changed chunks and three untouched files for the region callback. Only temporary copies receive edits.

## Public Anvil fixtures

Run `python scripts/validate_modern.py PATH_TO_CLI REAL_DIRECTORY PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` with the [four LeafAnvil test regions](https://github.com/LeafCraftDev/LeafAnvil/tree/55dbf574340280abb3f901d7baebf7fef7859bfe/api/anvil-api/src/test/resources/anvil/real) from [the MIT-licensed anvil-api](https://github.com/LeafCraftDev/LeafAnvil/blob/55dbf574340280abb3f901d7baebf7fef7859bfe/LICENSE-MIT). Supply the `real` directory and keep its subdirectories intact. The test validates each Git blob before copying it to a temporary world. It checks DataVersions 3465, 4671, 4788 and 5023, including string and compound palettes, 94,183 replacements, a one-field change, unchanged timestamps and preservation of two partially generated chunks. The JAR provides an independent LZ4 decoder. The optional JavaFX path enables pixel comparisons.

Two larger public [rust-anvil samples](https://github.com/wurstmineberg/rust-anvil/tree/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/assets) are available from Wurstmineberg under the [MIT license](https://github.com/wurstmineberg/rust-anvil/blob/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/LICENSE). Run `python scripts/validate_rust_anvil.py PATH_TO_CLI ASSETS_DIRECTORY --jar PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` with Pillow and the dependencies above. It checks both SHA-256 digests before use, makes temporary copies, compares selections and RGBA pixels with Java, verifies changed NBT independently and checks each compacted record against the source. One region lacks trailing sector padding. The reader accepts a complete final record in this case and rejects a short payload.

For seven additional public chunks, run `python scripts/validate_versions.py PATH_TO_CLI PATH_TO_FASTNBT --jar PATH_TO_MCA_SELECTOR_2.9.jar --javafx MODULE_PATH` with Pillow and the same Python dependencies. Supply a [pinned FastNBT checkout](https://github.com/owengage/fastnbt/tree/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9) or a folder containing the files listed in that script. It verifies each Git blob, constructs temporary regions at the stored coordinates, changes InhabitedTime, verifies every other tag, queries the results and compares rendered pixels. On the 1.12 sample it removes a two-block lilac and checks every remaining tag, including the neighboring metadata. It checks byte-for-byte preservation of pristine chunk records, repairs one deliberately cleared heightmap per copy, compares every tag, rejects a conflicting grid origin and checks a generated 1.14.4 chunk with alternating column tints.

The custom-height 1.17.1 fixture contains 2,560 numeric biome cells. All of them have biome ID 19. Java 2.9 falls back to ID zero for this array length, so its grass colors differ at 117 of 256 pixels. With 1,024-cell control grids of ID 19 and ID zero, each renderer reproduces the other's colors exactly. Rust preserves the fixture's stored tint. Changing the 512 underground cells leaves the surface unchanged. Tests shift nonuniform grids between the bottom and top of the 640-block dimension.
