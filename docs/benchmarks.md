# Windows benchmarks

[Back to MCA Selector](../README.md) · [Test guide](testing.md) · [Earlier measurements](benchmark-history.md)

On Windows, the PowerShell benchmarks now read [peak working set](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters) through the launched process handle after it exits. This captures short runs that finished between samples. Earlier results marked as sampled may understate the peak. Timings end before the memory query.

The current `benchmark.ps1` passes both `-Threads` and `-WriteThreads` to each program in every mode. Earlier versions set the writer count for field edits and chunk exports. Selection and image tests used the applications’ defaults, both four writers on this PC.

Selection benchmarks use an empty application cache for each process by default. Add `-ReuseQueryCache` for repeated searches. Each program then keeps its own private cache across runs. Compare the first launch in `warmup.csv` with the later launches in `runs.csv`. Neither mode clears the Windows file cache.

## Selecting and moving chunks

These Windows CLI medians include startup. Each cell gives elapsed time and peak working set. The [Rust build](https://github.com/vetoul/mca-selector-rust/commit/c130ff15acc4ace7f9af5c282560d625e16c12e1) and Java used the same inputs, worker counts and one writer. We excluded one warm-up per program.

| Workload | Rust | Java |
| --- | ---: | ---: |
| Search, 1 worker, Java 2.9 | 9,376.47 ms / 13.54 MiB | 32,429.93 ms / 745.60 MiB |
| Search, 12 workers, Java 2.9 with the merge fix | 1,302.82 ms / 17.29 MiB | 5,986.85 ms / 930.03 MiB |
| Shifted import, 4 workers, Java 2.9 | 69.94 ms / 7.38 MiB | 789.97 ms / 213.81 MiB |

The search ran `InhabitedTime < 1200 AND Status = full` on 4,194,304 generated chunks. Each comparison used four alternating pairs, fresh application caches and a warm Windows file cache. Every included CSV matched all 419,428 expected coordinates. All 4,097 input files kept their hashes.

We excluded the unmodified Java 2.9 results with 12 workers. Across five launches it missed 190 to 489 matching chunks per launch, always in whole regions. The second row uses a local Java 2.9 build with only the [merged callback fix](https://github.com/Querz/mcaselector/pull/636) applied. Both Java search configurations used JDK 24 with a 2 GiB heap limit.

To repeat the first row, use the [generated scale64 world](testing.md#run-the-optional-windows-tests) and a new PowerShell session with JDK 24. Set `$jar` to the original 2.9 JAR and `$cli` to the Rust CLI. Replace `OUTPUT_DIRECTORY` with the folder printed by the [benchmark](https://github.com/vetoul/mca-selector-rust/blob/cfb6c8e081717c23458d01c1400432deb8abd9c7/scripts/benchmark.ps1).

```powershell
$env:JDK_JAVA_OPTIONS='-Xmx2g'
./scripts/benchmark.ps1 -World target/scale64 -Jar $jar -Rust $cli -Threads 1 -WriteThreads 1 -Runs 4 -TimeoutSeconds 300 -Query 'InhabitedTime < 1200 AND Status = full'
python scripts/verify_scale_benchmark.py OUTPUT_DIRECTORY
```

The [import test](https://github.com/vetoul/mca-selector-rust/blob/c130ff15acc4ace7f9af5c282560d625e16c12e1/scripts/benchmark_positions.py) moved 1,024 generated chunks containing 8,192 entities and 1,024 gateways one region east and one north. It checked timestamps and typed NBT outside the timed interval. Six timed runs per program used all launch orders with a previous Rust build. Java used a 1 GiB heap limit. Each run used a fresh destination.

### Activity searches through block palettes

The [updated CLI](https://github.com/vetoul/mca-selector-rust/commit/4673aebd9187d29a95187a329da0f9147fcad335) reuses a palette check only when the bytes match a list already validated in the same chunk. On 16,384 generated chunks, `InhabitedTime < 1200 AND Status = full` took 14–15% less time than the [previous CLI](https://github.com/vetoul/mca-selector-rust/commit/cd4c5997d7033fa3f4a046887087ea2e8159a4e4) with repeated block palettes. Rotating each section’s palette and adjusting its indices kept the blocks in place and reduced the gain to 3–5%.

| DataVersion | Palette order | Updated Rust | Previous Rust | Java 2.9 |
|---|---|---:|---:|---:|
| 2730 (16 sections) | Repeated | 124.41 ms / 8.05 MiB | 145.15 ms / 8.09 MiB | 3,403.56 ms / 806.36 MiB |
| 2730 (16 sections) | Rotating | 134.38 ms / 8.05 MiB | 138.75 ms / 8.03 MiB | 3,298.68 ms / 778.54 MiB |
| 3465 (24 sections) | Repeated | 145.74 ms / 8.02 MiB | 171.57 ms / 8.12 MiB | 4,305.72 ms / 993.06 MiB |
| 3465 (24 sections) | Rotating | 161.23 ms / 8.02 MiB | 170.39 ms / 8.14 MiB | 4,199.19 ms / 1,009.08 MiB |
| 5141 (24 sections) | Repeated | 132.77 ms / 8.03 MiB | 141.52 ms / 8.02 MiB | — |
| 5141 (24 sections) | Rotating | 139.22 ms / 8.02 MiB | 149.02 ms / 8.02 MiB | — |

Each cell shows median elapsed time including startup and median peak working set. We rotated launch order across six timed runs after one warm-up per program. Each launch used one worker, one writer and a fresh application cache on the same Windows PC while it was in use. Java 2.9 ran on JDK 24 with a 1 GiB heap limit. For DataVersion 5141, only the Rust builds ran, checking activity alone during biome generation. Every run returned all 8,192 expected coordinates and no others. Input hashes and modification times stayed unchanged.

Two smaller sample worlds showed no speedup on the same query. On copies of the MCWorldLib sample (1,967 chunks) and FastAnvil sample (676 chunks), the Rust medians went from 81.69 to 82.92 ms and from 45.30 to 45.90 ms respectively. Both versions agreed with Java on every coordinate.

To reproduce the [generated benchmark](https://github.com/vetoul/mca-selector-rust/blob/4673aebd9187d29a95187a329da0f9147fcad335/scripts/benchmark_biome_filters.py), set `$before` and `$after` to the two Rust CLI paths and use the [Java settings](testing.md#run-the-optional-windows-tests).

```powershell
python scripts/benchmark_biome_filters.py $before $after $jar --javafx $mods --metadata --side 4 --csv repeated.csv
python scripts/benchmark_biome_filters.py $before $after $jar --javafx $mods --metadata --side 4 --vary-palettes --csv rotating.csv
```

## Combining metadata and block filters

On 16,384 generated 1.20.1 chunks, Rust and Java 2.9 returned identical selections for all six searches below. Each combines `Palette contains "gold_block"` with a metadata condition. The section list comes first on disk. Changing the palette order in each section preserves the block positions.

| Condition | Matches | Order | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/f69a8a82055a225b82201549537c5dd5c1669303) | Updated Rust | Java 2.9 |
|---|---:|---|---:|---:|---:|
| Status = full | 4,096 | Repeated | 136.87 ms | 133.50 ms | 3,518.68 ms |
| InhabitedTime < 1200 | 2,048 | Repeated | 127.10 ms | 132.30 ms | 3,443.95 ms |
| Status = empty | 0 | Repeated | 117.33 ms | 113.52 ms | 3,409.35 ms |
| Status = full | 4,096 | Rotating | 200.36 ms | 201.25 ms | 3,574.23 ms |
| InhabitedTime < 1200 | 2,048 | Rotating | 170.22 ms | 167.75 ms | 3,470.26 ms |
| Status = empty | 0 | Rotating | 133.08 ms | 132.42 ms | 3,380.47 ms |

These Windows CLI medians include startup. After a warmup, six runs used all launch orders on the same PC while it was in use. Each launch had a fresh application cache, one processing thread and one writer. Median peak working set ranged from 8.30 to 8.64 MiB for the two Rust builds and 917 to 928 MiB for Java on JDK 24 with a 1 GiB heap limit. All input hashes and timestamps stayed unchanged.

Checking each storage tag’s type and name together had a small effect. The six-run results above varied in both directions. In a separate 24-run comparison alternating just the Rust builds, the updated medians were 0.7–2.4% lower. Expect variation of this size on a shared PC.

Set `$before` to the linked Rust revision’s CLI, `$after` to the updated CLI and use the [Java settings](testing.md#run-the-optional-windows-tests). Omit the JAR and JavaFX arguments and add `--rounds 24` for the Rust-only comparison. Choose a fresh CSV path each time.

```powershell
python scripts/benchmark_biome_filters.py $before $after $jar --javafx $mods --combined --side 4 --csv combined.csv
python scripts/benchmark_biome_filters.py $before $after $jar --javafx $mods --combined --side 4 --vary-palettes --csv combined-rotating.csv
```

## Matching block palettes

An exact eight-block search on 16,384 generated chunks took 25% less time when neighboring sections repeated a palette. With a different order in every section the gain was 2%. Both layouts placed the same blocks at the same coordinates.

| DataVersion | Query | Palette order | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/0f6b1c6d3206ecdba7b9da8fb08ee28e14389573) | [Updated Rust](https://github.com/vetoul/mca-selector-rust/commit/8f5aec8cd0f05e12af5af8af12fdcdc888ee66cf) | Java 2.9 |
| --- | --- | --- | ---: | ---: | ---: |
| 3465 | Exact match | Repeated | 129.51 ms | 97.75 ms | 3,134.43 ms |
| 3465 | Exact match | Rotating | 156.56 ms | 153.40 ms | Unmeasured |
| 3465 | Contains all nine blocks | Repeated | 128.04 ms | 98.55 ms | 3,140.25 ms |
| 3465 | Contains all nine blocks | Rotating | 154.74 ms | 152.59 ms | Unmeasured |

These are median CLI times including startup on a Windows PC in use. Each program ran once to warm up, then six times in rotating order with one worker, one writer and a fresh application cache. Every launch matched the expected coordinates, 12,288 chunks for the exact search and 4,096 for the nine-block search. Input hashes and modification times stayed unchanged. Use the same CLI and Java paths as above.

```powershell
python scripts/benchmark_biome_filters.py $before $after $jar --javafx $mods --blocks --side 4 --rounds 6 --csv blocks.csv
python scripts/benchmark_biome_filters.py $before $after --blocks --side 4 --rounds 6 --vary-palettes --csv blocks-rotating.csv
```

## Editing numeric arrays

Changing an array element used to decode the whole NBT record again. The editor now copies the decoded tree once, writes just the affected words and checks the entire array against the encoded bytes. In [ten alternating pairs](testing.md#desktop-workflows) on Windows, the updated Rust build took less time in every pair for each operation below. Both builds used the same test source with the desktop feature disabled.

| In-memory operation | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/2601077c8647c2a8a3f4195f026e003a13a5a8c2) | Updated Rust |
| --- | ---: | ---: |
| Set one long by path | 4.41 ms | 1.69 ms |
| Fill one row in the array editor | 3.03 ms | 1.69 ms |
| Drag row 17 to the end | 3.17 ms | 1.79 ms |
| Swap two neighboring rows | 3.18 ms | 1.71 ms |
| Edit 1,024 packed fields individually | 2.08 ms | 0.86 ms |
| Edit the same fields in one batch | 2.95 µs | 1.70 µs |

The first four rows use a 131,072-word array in a generated 5 MiB record. Each launch times 16 pairs after warmup. The packed tests use two ranges of 512 five-bit fields in a 256-word array and 12 pairs per launch. Timings exclude drawing, fixture setup and verification of the saved copies. Peak working set includes setup, editing and verification. The medians show no consistent memory change. Set and fill went from 58.51 to 58.22 MiB, moves from 50.48 to 50.60 MiB and packed edits from 6.68 to 6.70 MiB.

### Named fields in the same record

The editor now writes the changed field directly into a new copy of the record. In [ten alternating pairs](testing.md#desktop-workflows) on Windows, all eight operations were faster in every pair. Both Rust builds used the same benchmark with desktop features enabled.

| In-memory operation | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/9eb8d4a62c0b0094ecba770bcc82db9e5287a881) | Updated Rust |
| --- | ---: | ---: |
| Rename a field | 4.44 ms | 1.77 ms |
| Remove a field | 4.45 ms | 1.75 ms |
| Change a Long using typed input | 2.92 ms | 1.72 ms |
| Change a Long using SNBT | 4.30 ms | 1.72 ms |
| Grow a String using typed input | 2.96 ms | 1.75 ms |
| Grow a String using SNBT | 4.44 ms | 1.76 ms |
| Add a Long using typed input | 2.99 ms | 1.71 ms |
| Add a Long using SNBT | 4.41 ms | 1.72 ms |

Each launch took 16 samples per operation on a generated 5 MiB record. The table shows the median of the per-launch medians. The timer excludes setup, drawing, saving and reopening. Median peak working set for the entire test process, including setup and verification, fell from 58.58 to 55.20 MiB.

### Editing a list of compounds

For [list edits](testing.md#desktop-workflows), the editor can copy encoded rows without rebuilding the rest of the record. We measured a 256-row list in a generated 5 MiB record on Windows. Both builds used the same test with desktop features enabled. The updated Rust build was faster in all ten alternating pairs for every operation.

| In-memory operation | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/1e9cef5a8eaa2e71436a25cf6a1e1120c46f09c5) | Updated Rust |
| --- | ---: | ---: |
| Drag row 17 to index 241 | 4.63 ms | 1.83 ms |
| Swap rows 17 and 241 | 4.78 ms | 1.82 ms |
| Delete row 17 | 4.66 ms | 1.81 ms |
| Paste a copy of row 17 at index 241 | 4.68 ms | 1.83 ms |

Each launch rotated the order of the four operations over 16 samples per operation. Timings exclude setup, copying the source to the clipboard, drawing and verifying the output. Median peak working set for the whole process was similar at 45.62 and 45.53 MiB.

### Array edits and undo history

The [desktop history test](testing.md#desktop-workflows) edits a 1 MiB long array alongside a 256 KiB byte array. Each trial repeats four actions three times, undoes all 12 changes and redoes them. On Windows, appending, deleting and pasting took less time in all ten alternating pairs. Median peak working set for the entire test process fell from 50.23 to 35.34 MiB.

| In-memory operation | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/385030accf614320eb01669d9ccc4b59b3389bc1) | Updated Rust |
| --- | ---: | ---: |
| Append a long | 1.212 ms | 0.730 ms |
| Delete a middle entry | 0.694 ms | 0.446 ms |
| Paste after a middle entry | 0.734 ms | 0.435 ms |
| Set a value | 0.216 ms | 0.211 ms |
| Undo one step | 0.7 µs | 96.3 µs |
| Redo one step | 0.6 µs | 96.3 µs |

The editor saves memory by releasing decoded copies of older large records. Restoring them takes longer because the editor decodes the retained bytes again. It keeps the most recent step ready for immediate reversal. Each launch included a warmup and eight timed trials. The table shows the median of the per-launch medians, excluding setup, drawing and result checks. Memory measurements include setup and verification.

## Player locations and beds

The [player benchmark](testing.md#filters-and-versioned-data) selects the union of player locations and personal spawn points on four generated 1.12.2 regions. Each run reads the same gzip files. Both Rust builds read the two positions together. The updated reader processes up to four groups of 32 files concurrently and reuses a gzip decoder within each group. Longer records still use the streaming decoder.

| Players | Workers | Matched chunks | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/c8cb07e3caa6cf3b059d7cc0646448692ea16d5b) | Updated Rust | Java 2.9 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 2,048 | 1 | 2,098 | 98.1 ms / 13.4 MiB | 86.7 ms / 13.4 MiB | 1,441.0 ms / 521.1 MiB |
| 2,048 | 4 | 2,098 | 104.8 ms / 13.5 MiB | 46.9 ms / 13.6 MiB | 1,423.1 ms / 897.6 MiB |
| 8,192 | 4 | 3,836 | 326.1 ms / 13.7 MiB | 122.5 ms / 14.5 MiB | 2,605.0 ms / 1,128.3 MiB |

Cells show median elapsed time including startup and median peak working set. At 8,192 players, concurrent reads cost about 0.8 MiB more than the previous Rust build and reduced elapsed time by 62%. Each row used the same four Windows logical processors, one writer and a 1 GiB Java heap limit. After one warmup, the three programs ran in all six launch orders. All outputs matched the expected coordinates and every source hash stayed unchanged. We left the Windows file cache intact.

## Checking entity tag types

The [entity filter](testing.md#images-and-scripts) distinguished 635 chunks where `Level.Entities` was a long array from chunks with lists or no such key. A script inspecting keys and types now skips the contents of lists and arrays after validating them. When a script opens a list or array, the editor’s decoder reads the whole tree and writes array elements directly to their final buffers.

| Windows CLI filter | Matches | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/dc58ac8af6125944111dd6b49f52b128aa629c86) | Updated Rust | Java 2.9 |
| --- | ---: | ---: | ---: | ---: |
| Entity tag type | 635 | 130.6 ms / 20.2 MiB | 64.9 ms / 15.0 MiB | 1,446.8 ms / 363.5 MiB |
| Activity across two versions | 896 | 63.2 ms / 15.7 MiB | 62.0 ms / 15.6 MiB | 1,447.3 ms / 372.7 MiB |
| Packed block row | 9,754 | 171.6 ms / 15.7 MiB | 165.5 ms / 15.5 MiB | 1,462.3 ms / 258.6 MiB |
| Activity at the chunk root | 1,634 | 98.2 ms / 15.2 MiB | 97.2 ms / 15.3 MiB | 1,388.8 ms / 248.2 MiB |

Each cell gives median time including process startup and median peak working set. The first two scripts read 2,048 chunks from temporary copies of two pinned rust-anvil samples. The last two read 16,384 generated chunks. The native engines, Java 2.9 and the trusted Groovy adapter shared the same four logical processors, one processing thread and one writer. After one warmup per program, the run order rotated for eight timed trials per program on the entity filter and four on each control. All 96 CSVs including warmups matched independently calculated coordinates. Every input hash stayed unchanged.

The entity filter cut elapsed time by 50% and peak memory by 26% compared with the previous native build. The trusted adapter took 1,166.2 ms on this filter. Its separate JVM is excluded from memory comparisons. The smaller differences on the other scripts need more care. In 20 additional alternating pairs of the two native builds, the packed filter went from 169.6 to 163.0 ms and the root activity filter stayed within 1% at 96.9 and 96.1 ms.

## Filtering older and newer chunks with one script

A [mixed-version activity filter](testing.md#images-and-scripts) read `InhabitedTime` from `Level` or from the chunk root on two pinned rust-anvil regions. Each program selected exactly the 896 coordinates expected by an independent NBT reader out of 2,048 chunks. All source hashes matched after every run.

| Windows CLI | Median elapsed | Median peak working set |
| --- | ---: | ---: |
| [Previous native engine](https://github.com/vetoul/mca-selector-rust/commit/df78b2469d0922f4b57361fcd88c9bb87ba6e2e1) | 137.8 ms | 20.7 MiB |
| Native engine with nested scalar reads | 66.7 ms | 15.7 MiB |
| Java 2.9 | 1,540.2 ms | 362.0 MiB |
| Rust with trusted Groovy | 1,205.7 ms | Separate JVM |

Each program ran once to warm up and eight more times in rotating order on the same four logical processors with one processing thread and one writer. Times include startup. The native engine can now skip allocating the section list when a script reads a field under `Level`. Scripts that inspect list contents still decode them.

A control using only a top-level field on 16,384 generated chunks took 102.8 ms before and 108.1 ms after the change. These medians cover four runs per build. Both returned the same 1,634 matches. In 20 more pairs alternating just the two Rust executables, the medians were 108.1 and 105.7 ms. A filter reading packed block data took 186.7 and 183.4 ms, with 9,754 matches. Neither control showed a consistent speed difference.

## Overview pointer lookup

At low zoom, many regions can share one pixel. To find the closest marker under the pointer, the editor now reuses the occupied rows recorded when it drew the overview. If the rows do not cover the whole target or belong to another world, the editor searches the world index as before.

The [pointer test](testing.md#run-the-optional-windows-tests) used 65,536 generated regions with one chunk each. Times are median microseconds per lookup over six alternating pairs of 512 lookups on the same four Windows logical processors. Both paths ran in one release build and matched an independent scan for every chunk. These times exclude drawing, cache construction and world loading.

| Region layout | Pixels per chunk | Without cached rows | With cached rows |
| --- | ---: | ---: | ---: |
| 256 × 256 | 0.001 | 92.66 | 0.098 |
| Single row | 0.00001 | 55.22 | 0.119 |
| Single row, pointer far outside | 0.00001 | 20.85 | 0.043 |
| Outposts 100 columns apart | 0.0001 | 0.136 | 0.105 |
| 256 × 256 | 0.1 | 0.189 | 0.189 |
| Single column | 0.1 | 0.165 | 0.166 |

The last two layouts still use the same narrow column search. The overview retains its 1.5 MiB limit for cached rows.

## Large rectangle selections

The [desktop history tests](testing.md#run-the-optional-windows-tests) start with a 256 × 256 region grid. Each run removes and restores ten progressively wider strips, then undoes and redoes all 20 edits. The [previous build](https://github.com/vetoul/mca-selector-rust/commit/1dd510204f307b4ac512cf858059f7c97ce657cd) kept 128 bytes of chunk bits in every tree entry. The updated build allocates them on demand and reuses them during edits. A fully generated world also needs fewer bit counts.

Each cell is a median across ten measured processes after one warmup. Launch order alternated on the same four logical processors. Both release builds used the same input masks and checked every region and count after each edit. Timings include history and live counts. They exclude drawing, startup and verification.

| Workload | Build | 20 drags | 20 undos | 20 redos | Peak working set |
|---|---|---:|---:|---:|---:|
| Partly generated, chunk mode | Previous | 95.6 ms | 47.7 ms | 47.4 ms | 137.9 MiB |
| Partly generated, chunk mode | Updated | 93.2 ms | 41.5 ms | 41.7 ms | 133.6 MiB |
| Dense, whole regions | Previous | 78.6 ms | 62.5 ms | 62.8 ms | 43.6 MiB |
| Dense, whole regions | Updated | 21.4 ms | 12.4 ms | 12.5 ms | 27.9 MiB |

Across all 60 actions, the median fell from 204.2 to 46.3 ms for whole regions and from 190.8 to 175.9 ms for partial terrain. Both whole-region runs slowed down in the third pair, to 307.7 and 153.1 ms respectively. The medians include that pair. An individual partial mask needs a separate allocation, so the memory savings depend on the mix of regions.

In a separate 12-pair comparison, the same 20 dense whole-region drags took **31.1 ms in Java 2.9 and 21.1 ms in Rust**. The Java harness used the original JAR’s [selection API](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/java/net/querz/mcaselector/selection/Selection.java) in the desktop's coordinate order on JDK 24. Only Rust recorded undo history. Both programs checked all regions and live counts. Chunk mode differs on empty positions, so its timings above compare only Rust builds.

### Recording and undoing large drags

Long drags share repeated masks within each edit. In chunk mode and in fully generated regions, the editor counts changed chunks directly. Undo and redo reuse the previous live count while the same world index is open. Reloading forces a recount, even if the new index has just as many chunks.

The [pointer tests](testing.md#run-the-optional-windows-tests) compared [0b4e8f9](https://github.com/vetoul/mca-selector-rust/commit/0b4e8f9aaff7ac24a1fff78b8588d55ae0782d0c) with the updated Rust build on identical 65,536-region fixtures. Values are medians from eight pairs after a warmup, alternating launch order on the same four logical processors. Each cell goes from previous to updated. The last timing column measures the full sequence within each process. The tests exclude drawing and verify selection masks and counts after each action.

| Terrain | 20 drags (ms) | 20 undos (ms) | 20 redos (ms) | All 60 (ms) | Peak working set (MiB) |
|---|---:|---:|---:|---:|---:|
| 64 repeating patterns | 125.5 → 71.8 | 55.6 → 24.7 | 56.4 → 24.7 | 232.4 → 121.7 | 134.1 → 43.1 |
| Distinct partial masks | 121.0 → 100.6 | 55.2 → 26.9 | 54.4 → 26.8 | 230.4 → 153.9 | 134.1 → 134.1 |
| Dense, whole regions | 28.4 → 22.5 | 17.1 → 9.3 | 17.3 → 9.4 | 62.3 → 41.1 | 28.3 → 28.3 |

Recording the drags and completing all 60 actions took less time in every pair across all three fixtures. Memory savings depend on repetition in the first 512 partial regions. Whole-region drags across gaps still require a recount because selected CSV positions can be empty. In ten separate pairs with [d8b61b2](https://github.com/vetoul/mca-selector-rust/commit/d8b61b2f6e394222a66995ba6ce6d98ed517bd61), those 20 drags took 37.5 → 37.7 ms.

In a repeat of the Java comparison above, 20 dense whole-region drags took a median **47.6 ms in Java 2.9 and 23.2 ms in Rust**. Rust was faster in all 12 pairs. This comparison covers selection changes, excluding undo, redo and rendering.

### Horizontal drags

A narrow selection can skip offscreen rows in each region column. For very wide or sparse rectangles, the editor still scans the stored keys in order. The [horizontal drag test](testing.md#run-the-optional-windows-tests) times 128 full-width drags and their undos on dense in-memory grids. Each drag selects one row of regions or one row of chunks. The timer includes live counts and history, excluding setup, mask verification and drawing.

| Grid in regions (X × Z) | Whole regions, [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/89f6c314d835cacfeaa9f3eadf83c634e362ff97) | Whole regions, updated | Chunks, previous | Chunks, updated |
| --- | ---: | ---: | ---: | ---: |
| 256 × 256 | 21.06 ms | 4.06 ms | 19.72 ms | 5.85 ms |
| 32 × 2,048 | 19.86 ms | 0.89 ms | 16.41 ms | 1.14 ms |
| 2,048 × 32 | 35.93 ms | 35.80 ms | 51.65 ms | 51.56 ms |
| 64 × 64 | 1.89 ms | 1.53 ms | 2.19 ms | 2.08 ms |

These are medians of 18 alternating pairs after one warmup per build on the same four Windows logical processors. Both processes peaked at about 34.8 MiB. An earlier run on four busy processors showed slower times for the widest grid. On the quieter set the difference was under 1% in both modes. A second ten-pair run with the broad history tests also showed little change on that grid.

Separately, repeating the 20 broad whole-region edits above on the same quieter processors took 34.8 ms in Java 2.9 and 34.6 ms in the updated Rust build. Rust was faster in seven of 12 pairs. The results were too close to call a winner.

### Growing parallel strips

A radius search can expand consecutive identical rows together. On a 128 × 128 region grid, the selection contained 11 full-height strips one region wide, 12 regions apart. Expansion stayed within the grid. The test checked every resulting region mask after timing.

| Radius in chunks | Regions selected | [Previous](https://github.com/vetoul/mca-selector-rust/commit/c53347ed87c8810f214dd5fdde357f2f6ca9e43b) | Grouped rows |
| ---: | ---: | ---: | ---: |
| 32 | 4,224 | 10.91 ms | 2.02 ms |
| 128 | 12,544 | 43.48 ms | 6.40 ms |

These Windows medians cover the selection calculation alone in isolated release builds. We alternated launch order for 12 measured pairs after two warmups. Scattered matches may have few repeated rows. To run the same layout in the workspace, use `cargo test --release --locked --test selection_radius large_radius_strips -- --exact --ignored --nocapture`. Copy `rust/tests/selection_radius.rs` into a separate checkout to test the previous revision.

On a separate 8 × 8 region fixture, the Windows CLIs searched for `xPos >= -32 AND xPos < 0` with radius 32. The scope covered region X from −2 through 0 and Z from −4 through 3. All 21 CSVs matched the expected 24,576 positions. Median time including startup and output was 111 ms for the previous Rust build, 113 ms with grouped rows and 959 ms for Java 2.9. Peak working set was about 15 MiB for both Rust builds and 320 MiB for Java. Each had one worker, one writer and fresh application caches. We ran one warmup and all six launch orders using copies of the central 64 regions from the generated scale64 world. The small Rust timing difference was within the run-to-run spread.

## Block counts and custom overlays

Each cell reports median time including startup and median peak working set on Windows. All three builds used the same selection, one worker, one writer and a fresh profile. One warmup preceded six measured runs per build and query in all six launch orders. Java 2.9 used its unmodified desktop sum API on JDK 24 with a 512 MiB heap limit. Runs used below-normal priority on a shared PC.

| World and query | Verified total | Preview 25 | [Build 390](https://github.com/vetoul/mca-selector-rust/commit/fcfc68d06442b5d72e99fd5fc26276989b5d4c8a) | Java 2.9 |
| --- | ---: | ---: | ---: | ---: |
| Generated terrain, activity path | 884,754,720 | 810.30 ms / 6.53 MiB | 436.19 ms / 6.32 MiB | 2,510.54 ms / 415.48 MiB |
| Generated terrain, stone | 272,182,742 | 697.61 ms / 6.58 MiB | 598.20 ms / 6.58 MiB | 3,479.77 ms / 416.52 MiB |
| MCWorldLib, activity path | 883,502 | 166.68 ms / 8.04 MiB | 48.65 ms / 6.55 MiB | 1,097.32 ms / 328.74 MiB |
| MCWorldLib, stone | 17,622,689 | 110.67 ms / 6.90 MiB | 88.83 ms / 6.93 MiB | 1,572.57 ms / 328.30 MiB |

The generated world has 147,456 chunks, each with one terrain section. The benchmark checked 603,979,776 indices and verified the 145 source files and their copies by SHA-256. The [MCWorldLib sample](https://github.com/MestreLion/mcworldlib/tree/f9d8970049e4894487d5711a94c29e63eabefbbc/data/New%20World) has 1,967 terrain chunks. Every reported total matched an independent Python calculation. The activity measurement uses the custom NBT path to `InhabitedTime`. The dedicated activity overlay has a separate implementation.

In a separate 24-pair run on the smaller sample, stone took 81.15 ms in Preview 25 and 77.68 ms in Build 390. Diamond ore took 78.38 and 78.85 ms, and the absent barrier block took 94.60 and 97.45 ms. The timing ranges overlapped for all three filters.

To repeat these checks, use the [generated terrain fixture and pinned sample](testing.md#run-the-optional-windows-tests). Set `$previous` and `$current` to the two extracted CLI paths, `$jar` to the trusted 2.9 JAR and `$entities` to the MCWorldLib sample directory. Run each command again with `--paths` to time the custom overlays.

```powershell
$env:JDK_JAVA_OPTIONS='-XX:ActiveProcessorCount=4 -Djava.awt.headless=true'
python scripts/benchmark_counts.py $previous $current target/terrain12 --terrain-side 12 --jar $jar --runs 6
python scripts/benchmark_counts.py $previous $current $entities --jar $jar --runs 6
```

### Block counts on Minecraft 1.12 terrain

For compatible single-ID counts, the editor skips sections without that ID and checks 32 blocks together. On 4,096 copies of the [FastAnvil 1.12 sample](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.12.chunk), median command time fell by 16.8–25.5% compared with [the previous build](https://github.com/vetoul/mca-selector-rust/commit/76f10f594a81cadbf19dccc739a5f43e367f434d). These results apply to this fixture. Worlds with extended IDs or blocks that need additional records use the general counter where necessary.

| Block | Verified count | Previous Rust | Updated Rust | Java 2.9 |
| --- | ---: | ---: | ---: | ---: |
| Stone | 52,113,408 | 102.68 ms | 85.18 ms | 1,448.78 ms |
| Iron ore | 589,824 | 101.47 ms | 80.59 ms | 1,260.62 ms |
| Diamond block | 0 | 105.71 ms | 81.63 ms | 1,395.42 ms |
| Oak leaves | 1,716,224 | 110.16 ms | 91.63 ms | 1,459.64 ms |
| Lava | 1,556,480 | 109.75 ms | 81.74 ms | 1,367.71 ms |

Each program used one worker, the same four regions and a fresh profile on Windows. Times include startup. After one warmup, the six measured runs covered all launch orders. Java used the desktop sum API on JDK 24 with a 512 MiB heap limit. Median peak working sets ranged from 13.03 to 13.04 MiB for the updated Rust build and from 338 to 372 MiB for Java.

The script builds temporary regions from the pinned chunk, checks every block ID and metadata nibble with NumPy, and verifies the input hashes after timing.

```powershell
python scripts/benchmark_counts.py $previous $current path/to/1.12.chunk --legacy --jar $jar --runs 6
```

## Verifying edited chunks

The [current writer](https://github.com/vetoul/mca-selector-rust/commit/b7ad79ed11826e328ce2505f4232a0f24c87dd60) reads editable NBT directly into fastnbt values and unpacks aligned block indices a word at a time. The [previous build](https://github.com/vetoul/mca-selector-rust/commit/86305e5090b25216b2fdbf27430fadc312109c51) already updates existing numeric fields in place. Both check the result before saving.

| Edit | Current Rust | Previous Rust | Java 2.9 |
| --- | ---: | ---: | ---: |
| Generated chunk with 24 MiB of arrays | 42.44 ms / 62.39 MiB | 43.10 ms / 62.32 MiB | 873.99 ms / 184.96 MiB |
| 33,554,432 numeric blocks | 105.83 ms / 7.96 MiB | 110.42 ms / 7.96 MiB | 1,374.22 ms / 289.43 MiB |
| 505 ore swaps in 128 chunks | 59.67 ms / 8.35 MiB | 62.86 ms / 8.44 MiB | 3,422.44 ms / 981.73 MiB |
| 3,663 ore swaps in 962 chunks | 280.93 ms / 9.57 MiB | 337.89 ms / 9.57 MiB | 16,611.31 ms / 944.54 MiB |

Each cell gives median elapsed time and peak working set over six runs on the same Windows PC. After one warmup per executable, the runner tried all six launch orders. Each CLI used one worker and one writer. Java used JDK 24.0.2 with a 2 GiB heap limit and modified a temporary copy in place. Rust wrote a separate output from the same input. Timing includes process startup and writing. Verification ran outside the timer.

The array test changes a version tag and checks the entire record. Changing that tag does not upgrade a save. The [MCWorldLib sample](https://github.com/MestreLion/mcworldlib/tree/f9d8970049e4894487d5711a94c29e63eabefbbc/data/New%20World) tests replace diamond ore with gold ore and check every selected block, heightmaps, lighting invalidation, timestamps, entity records and all unselected chunks.

The extended test first checks all 964 ore-bearing chunks in both Rust builds. In a separate full run, Java matched all 63,176,704 selected block positions but raised both motion heightmaps above dry glow lichen in chunks `(-3, 21)` and `(4, 20)`. The timed comparison leaves those chunks untouched in all three programs and checks the same 63,045,632 selected positions in each output.

In a second set of six runs on the 962-chunk selection, medians were 295.62 ms in the current build, 298.80 ms in the previous build and 13,880.09 ms in Java. The current build beat the previous build in nine of the twelve paired trials. The size of the improvement varied between runs.

Set `$after` and `$before` to the two Windows CLI paths. Use the [test guide](testing.md#run-the-optional-windows-tests) for `$jar` and `$entities`. Choose new CSV paths.

```powershell
python scripts/benchmark_world_edit.py $after $before $jar arrays.csv --large-arrays
python scripts/benchmark_world_edit.py $after $before $jar ore.csv --sample $entities
python scripts/benchmark_world_edit.py $after $before $jar extended.csv --extended-sample $entities
python scripts/benchmark_world_edit.py $after $before $jar numeric.csv --numeric
```

The numeric test generates 512 full-height 1.12 chunks with both repeater IDs and all 16 metadata values. It replaces the repeaters with stone and checks all 33,554,432 saved block IDs, metadata values and the height of every column. It uses a plain target so all three programs perform the same operation.

## Finding older chunks after an activity search

On 65,536 generated chunks, the [updated CLI](https://github.com/vetoul/mca-selector-rust/commit/5b7e4750df3dbbdbe7df84e9fb890d050e94b815) saved the data versions it read during the activity search. The first search took 13 ms longer at the median. The two searches together took 45% less time than the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/8d5351fb581bb145712feba05e86463dc22587a8). These results require an unchanged world on NTFS.

| Search | Matches | Updated Rust | Previous Rust | Java 2.9 |
|---|---:|---:|---:|---:|
| `InhabitedTime < 1200` | 6,562 | 493.3 ms / 7.69 MiB | 480.6 ms / 7.79 MiB | 5,384 ms / 619 MiB |
| `DataVersion < 3465` | 16,384 | 24 ms / 7.40 MiB | 453 ms / 7.53 MiB | 4,564 ms / 616 MiB |
| Median of each pair’s total time | | 516 ms | 938 ms | 9,524 ms |

The [benchmark](https://github.com/vetoul/mca-selector-rust/blob/233592bfefa5bd5a9d0a4380a880f6d1097f945e/scripts/benchmark_versions.py) ran each pair in two processes with one fresh profile, one processing thread and one writer. Both Rust builds used the same release settings. All three programs had access to the same eight logical processors. Java used JDK 24.0.2 with a 2 GiB heap limit. The Windows file cache stayed enabled. The table shows medians for launch-to-exit time and peak working set across all six program orders after warmup. All 42 CSVs matched the expected coordinates. Input hashes and timestamps stayed unchanged.

## Block searches and entity counts

The [Windows development build](https://github.com/vetoul/mca-selector-rust/commit/cb102998415de3ab89245686225382b92fdecb6d) reads named block palettes and list lengths together. A block search can skip the biome grid. A count alone can skip both palettes. Each cell shows median time from launch to exit and median peak working set.

| Filter | Matches | Rust | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/a312020b7208258b95fa8ed5300fe8ffb47d86d6) | Java 2.9 |
|---|---:|---:|---:|---:|
| `Palette contains stone AND #TileEntities > 0` | 81 | 154 ms / 6.82 MiB | 184 ms / 7.64 MiB | 2,738 ms / 393.67 MiB |
| `#TileEntities > 0` | 81 | 140 ms / 6.59 MiB | 144 ms / 6.67 MiB | 3,563 ms / 382.55 MiB |
| `#Entities > 0` | 201 | 153 ms / 6.94 MiB | 147 ms / 6.92 MiB | 2,779 ms / 387.43 MiB |
| `Palette contains "glow_lichen"` | 2,912 | 405 ms / 7.11 MiB | 638 ms / 7.66 MiB | 5,013 ms / 621.33 MiB |

The first three searches used a copy of the [1,967-chunk MCWorldLib sample](testing.md#imports-and-split-worlds). The last used 16 copies of a [FastAnvil region](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.19.4.mca) with adjusted chunk coordinates, totaling 10,816 chunks. All 168 CSVs including warmups matched coordinates decoded independently with nbtlib. Input hashes and timestamps stayed unchanged.

We ran `scripts/benchmark.ps1` twice per filter with `-BaselineRust`, `-Threads 1 -WriteThreads 1 -Runs 6` and a fresh application cache per launch. Each session included a warmup and all six launch orders. The three CLIs had access to the same eight logical processors on one Windows PC. Java used JDK 24.

In a separate rotation with the two Rust builds above and [an earlier build](https://github.com/vetoul/mca-selector-rust/commit/4d0985d5b51499a03c58e8139b00c9fd3140bf48), the new build finished the combined search first against each of the others in 35 of 36 comparisons. The live entity count gave mixed results. It took 6 ms longer than the previous Rust build in the table, but 4 ms less in a 60-round Rust-only follow-up.

### Searches in dense entity lists

Each generated world contained 16,384 chunks and 1,040,384 top-level mobs. The older world stored them in terrain chunks. The newer one kept them in separate entity files. Each chunk also had one passenger cow. Counting passengers would give an incorrect selection in both tests.

| Storage and filter | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/3695ba8a1f7db3b6b97ca1b0e2fbf0e828e1bf24) | Updated Rust | Java 2.9 |
| --- | ---: | ---: | ---: |
| Embedded, `Entities contains "pig,cow"` | 238 ms | 214 ms | 3,231 ms |
| Separate, `Entities contains "pig,cow"` | 286 ms | 246 ms | 3,543 ms |
| Embedded, `#Entities >= 64` | 172 ms | 181 ms | 3,270 ms |
| Separate, `#Entities >= 64` | 209 ms | 212 ms | 3,424 ms |

These Windows CLI medians include startup. The [filter benchmark](https://github.com/vetoul/mca-selector-rust/blob/6b3f2ae533771af771597e51f17900a0c7b8bc97/scripts/benchmark_biome_filters.py) used `--entities --side 4 --threads 1`, one writer, one warmup and all six launch orders. Java ran on JDK 24 with a 1 GiB heap limit. Every name search selected the expected 4,096 chunks and every count selected 8,192. The input hashes stayed unchanged. Median peak working set ranged from 13.1 to 13.4 MiB for the updated Rust build and 664 to 694 MiB for Java.

Name searches improved consistently. In a second comparison with `--rounds 18` and both Rust builds restricted to the same four logical processors, the updated reader was faster in 35 of 36 name searches. Medians fell from 131 to 117 ms for embedded lists and 142 to 127 ms for separate files. Counts were mixed. They were slower in the three-program run above and slightly faster in the paired run, from 104 to 102 ms and 115 to 112 ms respectively.

### Combined searches on Minecraft 1.12 terrain

The editor can stop searching a chunk after it finds a match for each requested group of numeric block states. It tracks up to four groups, including names with the same ID and different metadata, such as stone and granite. Exact palette comparisons, longer searches and names that need a block entity still use the complete palette.

These filters ran on 4,096 copies of the [FastAnvil 1.12 chunk](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.12.chunk). Each editor read the same four generated regions with one worker and one writer. The table shows median Windows times including startup. After a warmup, six runs covered all launch orders. Java used JDK 24 and a 1 GiB heap limit. All output coordinates matched and the input hashes stayed unchanged.

| Filter | Chunks | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/fe1f7cc085c258cec51aa907360327184101a319) | Updated Rust | Java 2.9 |
|---|---:|---:|---:|---:|
| `Palette contains stone AND Biome contains forest` | 4,096 | 188 ms | 105 ms | 1,181 ms |
| `Palette contains "diamond_block" AND Biome contains forest` | 0 | 187 ms | 106 ms | 1,300 ms |
| `Palette contains "iron_ore" AND #TileEntities = 0` | 4,096 | 165 ms | 95 ms | 1,025 ms |

Median peak working set was about 13.5 MiB for both Rust builds and 372–393 MiB for Java. The repeated chunk gives either all matches or none. For a mixed result, run `python scripts/benchmark_biome_filters.py $previous $current $jar --blocks --side 2 --csv results.csv`. Its `legacy-combined` case checks all 512 expected matches for forest and gold across 4,096 generated chunks.

### Searching for several numeric blocks

On a generated 1.12 world with 4,096 chunks, the three multi-block queries took 22–24% less time than in the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/5b4fc8969ed10f47e809f3f9b7bfca611e2c6b86). The single-block control changed by less than 1%. All three programs selected exactly the expected coordinates and the input hashes stayed unchanged.

| Query | Matches | Previous Rust | Updated Rust | Java 2.9 |
| --- | ---: | ---: | ---: | ---: |
| Gold block | 1,024 | 61.3 ms | 61.1 ms | 1,191.5 ms |
| Stone and gold block | 1,024 | 79.3 ms | 60.9 ms | 1,344.8 ms |
| Stone and granite | 2,048 | 80.1 ms | 61.0 ms | 1,612.4 ms |
| Granite or gold block | 2,560 | 84.7 ms | 65.8 ms | 1,738.0 ms |

These are Windows CLI medians including startup. Each program used one worker and one writer on the same four logical processors. We ran one warmup and six timed rounds covering every launch order. Median peak working set ranged from 14.1 to 14.4 MiB across both Rust builds and 422 to 488 MiB for Java on JDK 24 with a 1 GiB heap limit.

The fixture contains mostly stone. One granite block in section 13 marks even X coordinates. A gold block in section 14 marks every fourth Z coordinate. To repeat the test, run `python scripts/benchmark_biome_filters.py $previous $current $jar --legacy-membership --side 2 --csv results.csv`.

On the repeated FastAnvil sample above, stone and lilac went from 156.8 to 84.6 ms. Stone, granite, diorite and andesite went from 156.2 to 84.5 ms. Both searches finished sooner in every one of 24 alternating pairs. The single-name controls for stone and lilac changed by less than 1%. Use `python scripts/benchmark_legacy.py $previous $current target/bench-legacy --runs 24` with the [generated sample](#reproduce-the-cli-benchmarks).

## Finding fully generated chunks after an activity search

The [Windows development build](https://github.com/vetoul/mca-selector-rust/commit/c280650da76feb2056bbe842ce7ad300ef7b7ae5) saves built-in generation stages during an activity scan. On 65,536 detailed chunks, the next process read 0.11 MiB to find all fully generated chunks. The [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/0dd60a9351be40bfcbaafe7f420030d364ba8b0e) read 257 MiB.

| Generated chunks | CLI | First activity search | Follow-up `Status = full` | Both searches | Peak memory during follow-up |
|---|---|---:|---:|---:|---:|
| 65,536 detailed | Rust | 522 ms | 48 ms | 577 ms | 7.49 MiB |
| 65,536 detailed | Previous Rust | 536 ms | 557 ms | 1,116 ms | 7.56 MiB |
| 65,536 detailed | Java 2.9 | 5,136 ms | 5,474 ms | 11,989 ms | 611 MiB |
| 4,194,304 flat | Rust | 20.98 s | 0.139 s | 21.12 s | 10.33 MiB |
| 4,194,304 flat | Java 2.9 | 70.56 s | 64.47 s | 135.04 s | 1,602 MiB |

Each pair started with an empty application cache and used two processes on the same Windows PC with one worker, one writer and access to the same eight logical processors. We left the Windows file cache intact. After one warmup per program, we timed all six launch orders on detailed terrain and two alternating rounds on flat terrain. Each column reports its own median, including the total time per pair. The larger test gives a two-run estimate for this specific sequence.

The first search matched 6,562 detailed chunks or 347 flat chunks. Every chunk matched the second search. All 54 CSVs matched the expected coordinates, including warmups. Input hashes and timestamps stayed unchanged.

To repeat with PowerShell 7 and JDK 24, set `$jar`, `$rust` and `$before` to the [Java 2.9 JAR](https://github.com/Querz/mcaselector/releases/tag/2.9) and the CLIs built from the two Rust revisions above. Use fresh fixture directories.

```powershell
& $rust -m fixture --side 8 --terrain -o target/detailed8
& $rust -m fixture --side 64 -o target/flat64
$common = @{ Jar = $jar; Rust = $rust; Threads = 1; WriteThreads = 1; Query = 'Status = full' }
./scripts/benchmark.ps1 @common -World target/detailed8 -FirstQuery 'InhabitedTime < 1200' -BaselineRust $before -Runs 6 -TimeoutSeconds 180
./scripts/benchmark.ps1 @common -World target/flat64 -FirstQuery 'InhabitedTime < 1' -Runs 2 -TimeoutSeconds 720
```

## Total activity, find an area and total the selection

On 65,536 generated terrain chunks the [Windows development build](https://github.com/vetoul/mca-selector-rust/commit/a4773b04b58b48aa6226a708b7186ea250af1540) saved 545 ms over the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/2b3154e48f19ad9193450afb350fcb33657b4d22) across three launches. The first total took 15 ms longer and used 1.4 MiB more peak memory. Checking the saved coordinates during that pass let the search and selected total reuse the values.

| Application | Total activity | Stored X/Z search | Selected total | All three |
|---|---:|---:|---:|---:|
| Rust | 510 ms / 7.7 MiB | 29 ms / 7.4 MiB | 29 ms / 7.3 MiB | 566 ms |
| Previous Rust | 495 ms / 6.3 MiB | 504 ms / 7.8 MiB | 105 ms / 6.3 MiB | 1,111 ms |
| Java 2.9 | 6,097 ms / 409.9 MiB | 3,153 ms / 332.7 MiB | 3,367 ms / 336.9 MiB | 12,939 ms |

Each sequence started with an empty application cache. Each process had one worker, one writer and the same eight logical processors on Windows. Java used JDK 24, its desktop `SelectionSummer` for totals and its CLI for the search. After one warmup we timed all six launch orders. Each column reports its own median, including the total time per sequence. Memory is peak working set per process.

All 21 sequences gave 393,184,320 ticks across the world and 59,214,000 ticks for the same 10,000 chunks from −32 to 67 on both axes. Terrain hashes and timestamps stayed unchanged. A [stored-coordinate search with no prior scan](#location-and-stored-coordinates-after-preview-22) still needs the original chunk data.

Run `python scripts/benchmark_totals.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar totals.csv --previous OLD_CLI` with the [test dependencies](testing.md#terrain-and-overlays).

## First search on sparse terrain

The [new Windows CLI](https://github.com/vetoul/mca-selector-rust/commit/70d545b5f7373441b31aeaa6ef24380b3d5b0e9d) opened each region once to check its header and read the selected chunks. With one chunk in each of 2,048 files, it used 2,048 fewer read calls and took 20% less time at the median than the [previous CLI](https://github.com/vetoul/mca-selector-rust/commit/782bece2598cba73b7f9500fe6baba7ef758661c). Both Rust builds checked the stored coordinates.

| Windows CLI | Median time | Peak memory | Read calls | Data read |
|---|---:|---:|---:|---:|
| Rust, single pass | 325 ms | 9.86 MiB | 4,352 | 24.98 MiB |
| Rust, previous | 406 ms | 10.00 MiB | 6,400 | 32.98 MiB |
| Java 2.9 | 2,689 ms | 314.95 MiB | 3,608 | 21.13 MiB |

These are medians from two sets of six timed rounds on the same Windows PC, with one warmup per set, all six launch orders, one worker, one writer and a fresh application cache for every launch. The new CLI beat the previous one in 11 of 12 rounds. Its slowest run took 2,661 ms, compared with 291–420 ms for the others. All 42 CSVs matched the 1,344 expected coordinates. The input hashes and timestamps stayed unchanged.

The benefit was smaller on dense terrain. In ten alternating pairs, a first-row or first-column search on 65,536 chunks went from 498 to 474 ms on detailed terrain and from 312 to 317 ms on flat terrain. [Java can still win on large, cold coordinate searches](#location-and-stored-coordinates-after-preview-22).

To reproduce the sparse comparison with PowerShell 7 and JDK 24, use new output paths and allow about 17 GiB for the generated source world. Run the last command twice.

```powershell
& $before -m fixture --side 64 -o target/scale64
$points = foreach ($x in -32..31) {
    foreach ($z in -16..15) { "$x;$z;$($x*32+10);$($z*32+10)" }
}
$points | Set-Content -Encoding utf8 target/one.csv
& $before -m export -w target/scale64 -s target/one.csv -o target/sparse
./scripts/benchmark.ps1 -World target/sparse -Rust $after -BaselineRust $before -Jar $jar -Threads 1 -WriteThreads 1 -Runs 6 -Query 'xPos >= -512 AND zPos < 384'
```

## Searching by location, then by activity

On 65,536 generated terrain chunks, the [Windows development build](https://github.com/vetoul/mca-selector-rust/commit/782bece2598cba73b7f9500fe6baba7ef758661c) took 45% less time than [Preview 23](https://github.com/vetoul/mca-selector-rust/tree/6cc1a3436b5e5e1fa64cc567da0f95bed985671d) for the two searches together. The first search checked stored coordinates and kept the activity values it had already read. The second process could then filter by activity without reading those chunks again.

| Windows CLI | Coordinates | Activity | Both searches | Activity peak | Activity reads |
|---|---:|---:|---:|---:|---:|
| Rust development build | 573 ms | 55 ms | 640 ms | 7.53 MiB | 0.11 MiB |
| Rust Preview 23 | 566 ms | 567 ms | 1,157 ms | 7.83 MiB | 256.66 MiB |
| Java 2.9 | 3,272 ms | 4,495 ms | 8,485 ms | 613.60 MiB | 21.13 MiB |

The first search took 7 ms longer than Preview 23 at the median. The pair was faster in all six rounds, including the four where Preview 23 finished in under 1.3 seconds. [Some cold coordinate searches](#location-and-stored-coordinates-after-preview-22) still favor Java.

A separate test isolated the first search. It selected the first row or column of each region using `xPos` and `zPos`. With one logical processor, ten alternating pairs and a fresh cache each time, median runtime changed from 339 to 305 ms on flat terrain, 494 to 497 ms on detailed terrain and 124 to 125 ms on the two [rust-anvil samples](testing.md#public-anvil-fixtures). The change mainly helps a subsequent activity search.

Each pair in the table started with its own empty application cache. Both searches ran in separate processes on the same Windows PC with eight logical processors available, one worker and one writer. After one warmup per program, the six rounds covered all six launch orders. The combined column is the median of the six sums. All 42 CSVs matched the expected coordinates, 10,000 for the first query and 6,562 for the second. All 65 input files kept their hashes and timestamps.

To reproduce with the extracted CLIs and Java 2.9 on JDK 24, generate a new terrain fixture and run in PowerShell 7.

```powershell
& $after -m fixture --terrain --side 8 -o target/terrain8
./scripts/benchmark.ps1 -World target/terrain8 -Rust $after -BaselineRust $before -Jar $jar -Threads 1 -WriteThreads 1 -Runs 6 -FirstQuery 'xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68' -Query 'InhabitedTime < 1200'
```

With `-FirstQuery`, match `first.csv` and `runs.csv` by `Program` and `Run`. The latter reports the second launch and the sum in `PairMilliseconds`. Run 0 is the warmup. Its second launch goes to `warmup.csv`. Both searches use the same selection and radius options. The script checks both outputs against Java.

## Combining activity and generation status

For `InhabitedTime < 1200 AND Status = full`, [Preview 23](https://github.com/vetoul/mca-selector-rust/tree/6cc1a3436b5e5e1fa64cc567da0f95bed985671d) skipped status reads for chunks already ruled out by activity. The [previous development CLI](https://github.com/vetoul/mca-selector-rust/commit/19a8885f327f7e61e39d0739f41b65e95996f328) could only reuse activity across launches for searches limited to activity and location.

| Windows CLI | First launch | Repeat launch | Repeat peak | Repeat reads |
|---|---:|---:|---:|---:|
| Rust Preview 23 | 559 ms | 114.3 ms | 7.70 MiB | 26.24 MiB |
| Previous Rust | 531 ms | 518.1 ms | 7.54 MiB | 256.79 MiB |
| Java 2.9 | 4,260 ms | 4,321.8 ms | 608.13 MiB | 21.14 MiB |

The first launch took 28 ms longer than the previous Rust build in this run. Subsequent launches took 78% less time at the median. The benefit depends on how many chunks the activity threshold rules out. The desktop can still read all statuses to keep a complete in-memory index for later edits to the filter.

Each program started with a separate empty application cache. Repeat columns show medians across six runs per program in all six orders. The Windows PC allowed eight logical processors, with one processing worker and one writer per program. Every CSV matched the 6,562 expected coordinates out of 65,536 generated chunks. All 65 input files kept their hashes and timestamps.

Use the same fixture and command as the [activity test](#repeating-an-activity-search) below with `-Query 'InhabitedTime < 1200 AND Status = full'`.

## Repeating an activity search

A complete search for `InhabitedTime < 1200` can now populate the activity cache without first rendering a map. On 65,536 generated terrain chunks, the [updated Windows CLI](https://github.com/vetoul/mca-selector-rust/commit/0d013703d031a96f6475d3f120d40361e7fdaa57) read 0.11 MiB on repeat launches. The [previous CLI](https://github.com/vetoul/mca-selector-rust/commit/2c246ba5c682c55711d7efd8ca08fb48043140f9) reread 256.54 MiB.

| Windows CLI | First launch | Repeat launch | Repeat peak | Repeat reads |
|---|---:|---:|---:|---:|
| Rust with activity reuse | 530 ms | 44.4 ms | 7.45 MiB | 0.11 MiB |
| Previous Rust | 547 ms | 528.3 ms | 7.56 MiB | 256.54 MiB |
| Java 2.9 | 4,967 ms | 4,301.9 ms | 603.55 MiB | 21.13 MiB |

The first column of times is one launch per program with an empty application cache. The remaining columns are medians over six more launches per program in all six orders. The test used the same Windows PC, eight logical processors available, one processing worker and one writer. All 21 CSVs matched the 6,562 expected coordinates. All 65 input files kept their original hashes and timestamps. The 64 activity rows used 61,162 bytes before SQLite overhead. These results apply to this filter and fixture. Cold stored-coordinate searches can still be [slower than Java](#location-and-stored-coordinates-after-preview-22).

To repeat with the extracted CLIs and the original Java 2.9 JAR on JDK 24, generate a new world and run in PowerShell 7.

```powershell
& $after -m fixture --terrain --side 8 -o target/terrain8
./scripts/benchmark.ps1 -World target/terrain8 -Rust $after -BaselineRust $before -Jar $jar -Threads 1 -WriteThreads 1 -Runs 6 -ReuseQueryCache -Query 'InhabitedTime < 1200'
```

The [larger test](testing.md#run-the-optional-windows-tests) changes thresholds and adds coordinate limits across separate launches on 4,194,304 chunks.

## Filtering after a map render

On NTFS the default `InhabitedTime < 1200` filter can reuse values from rendered map tiles. Each CLI exported 64 generated regions as a PNG, then ran the filter in a second process. The two launches shared a fresh application cache. On these builds, areas that had never been rendered still required a scan.

| Windows CLI | Render | First filter | Both launches | Render peak | Filter peak | Filter reads |
|---|---:|---:|---:|---:|---:|---:|
| [Rust with the updated renderer](https://github.com/vetoul/mca-selector-rust/commit/586aa8bce790ec0966b84ba532a6f0807600eb62) | 2,284 ms | 73.3 ms | 2,367 ms | 24.67 MiB | 7.51 MiB | 0.11 MiB |
| [Rust before both changes](https://github.com/vetoul/mca-selector-rust/commit/99d40f88e5cd9370c0f4fec3e321dd4dd775128b) | 3,961 ms | 533.0 ms | 4,848 ms | 24.61 MiB | 7.62 MiB | 256.79 MiB |
| Java 2.9 | 46,346 ms | 5,275.4 ms | 51,738 ms | 846.63 MiB | 607.84 MiB | 21.13 MiB |

Medians of six rounds after one warmup on the same Windows PC, with all six launch orders, one processing worker and one writer. The combined column uses the sum of the two times for each pair. All 21 maps matched at 4,096 × 4,096 pixels. All 21 selections matched the 6,562 expected slots out of 65,536. Input hashes and timestamps stayed unchanged. Activity data added 76 KiB to SQLite, including page overhead.

[Storing activity alone](https://github.com/vetoul/mca-selector-rust/blob/887f60538a44836cd9b606d6c26ca3184f51aba5/docs/benchmarks.md#filtering-after-a-map-render) sped up the filter but gave mixed results for the full workflow. To isolate the renderer, we also ran eight alternating pairs with activity enabled in both Rust builds and the same two logical processors available. Median PNG export fell from 3.29 to 2.51 seconds and median process CPU time fell from 3.11 to 2.15 seconds. The new renderer was faster in seven pairs. Its slowest export took 7.03 seconds, versus 3.77 seconds for the earlier renderer. All 18 additional maps and selections matched, including warmups.

The [renderer](https://github.com/vetoul/conic-worldmap/commit/431b83217807791d998e84ff0b5554b0630e5877) skips transparent blocks in packed surface rows and indexes legacy block colors by numeric ID. The benefit depends on terrain and zoom. Both Windows executables matched Java across [72 maps](testing.md#public-anvil-fixtures) from Minecraft 1.8.9 through 1.21.1.

To reproduce the three-program comparison, generate `target/terrain8` with `-m fixture --terrain --side 8`. Set the executable and Java paths, then run in PowerShell 7 with FFmpeg and FFprobe on PATH.

```powershell
$regions = foreach ($x in -4..3) { foreach ($z in -4..3) { "$x;$z" } }
$regions | Set-Content target/area8.csv -Encoding utf8
./scripts/benchmark.ps1 -World target/terrain8 -RenderBeforeQuery target/area8.csv -Rust $after -BaselineRust $before -Jar $jar -JavaFxModulePath $mods -Threads 1 -WriteThreads 1 -Runs 6 -TimeoutSeconds 240
```

## Location and stored coordinates after Preview 22

On a generated 4,194,304-chunk world, the [Windows CLI](https://github.com/vetoul/mca-selector-rust/commit/21d2b36081f858d4c2e91427596ade274b42ac42) was faster on the circle and slower on the stored coordinate query. Each cell shows median time including startup and CSV output, then median peak working set.

| Filter | Chunks selected | Rust | Java 2.9 |
| --- | ---: | ---: | ---: |
| Circle around (40, 16), radius 127 | 50,917 | 69 ms / 6.25 MiB | 2,865.5 ms / 561 MiB |
| Stored X and Z from −32 through 67 | 10,000 | 39,107 ms / 8.36 MiB | 2,163 ms / 361 MiB |

Rust checks the saved `xPos` and `zPos` in every chunk. Java 2.9 skips regions using their filenames. Windows recorded 16,432 MiB of reads in Rust and 21 MiB in Java, including cached reads. To select by **map location**, `Rectangle contains -32;-32;67;67` took 46 ms in Rust. It found the same 10,000 chunks here. [Misplaced chunks can give different results](cli.md#filters-and-selection-files).

Both programs used one worker and one writer on the same PC. Each had one warmup and six timed runs, alternating launch order. All 28 selections matched independently calculated coordinates. Input hashes stayed unchanged. We excluded a separate 12-worker comparison because one Java selection missed 128 chunks in region (1, 2).

To repeat on the [generated world](testing.md#run-the-optional-windows-tests), use the original 2.9 JAR on JDK 24 and the extracted Rust CLI.

```powershell
$bench = @{World='target/scale64'; Jar=$jar; Rust=$after; Threads=1; WriteThreads=1; Runs=6; TimeoutSeconds=240}
./scripts/benchmark.ps1 @bench -Query 'Circle contains "40;16;127"'
./scripts/benchmark.ps1 @bench -Query 'xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68'
```

### Repeating stored coordinate searches

The [coordinate cache](https://github.com/vetoul/mca-selector-rust/commit/18c9048dcadd3d565237e3c86a392916b092b941) records regions where every occupied slot passed an X/Z check. On the same 4,194,304-chunk fixture, each program ran the 10,000-chunk query above in seven separate processes. The first process started with an empty application cache. Each program kept its own cache for the six later runs. We used all six launch orders, one worker and one writer. All 21 selections matched the expected positions.

| Windows CLI | First launch | Median repeat | Median repeat peak | Median repeat reads |
|---|---:|---:|---:|---:|
| Java 2.9 | 2,123 ms | 2,146 ms | 359.10 MiB | 21.13 MiB |
| Rust before | 43,256 ms | 32,054 ms | 8.37 MiB | 16,432 MiB |
| Rust with coordinate checks | 34,596 ms | 381 ms | 9.54 MiB | 16.93 MiB |

The first Rust search still decodes the whole world. In three extra launches per program with fresh application caches, the new build took 29.0–31.3 s and the previous build took 30.1–33.0 s. Windows file caches were left alone. For a map area, use `Rectangle` to avoid this initial scan. For stored coordinates, [cache invalidation](cli.md#filters-and-selection-files) lets subsequent searches read just the headers of unchanged, verified regions. Clearing two regions in a copy of the cache left 4,094 reusable entries. The other executable rescanned the two regions and restored the full set.

To repeat with the same `$bench` parameters, set `$before` to the earlier CLI, `$after` to the updated one and `$bench.Rust = $after`.

```powershell
./scripts/benchmark.ps1 @bench -BaselineRust $before -ReuseQueryCache -Query 'xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68'
```

### Stored coordinates with an activity limit

Adding `AND InhabitedTime < 1200` to the same window selected 1,010 chunks. The [new packaged CLI](https://github.com/vetoul/mca-selector-rust/commit/f7f7b3e9c3468bdf6f784af600098a7e191b0de7) and [previous package](https://github.com/vetoul/mca-selector-rust/commit/b24c56623c9e8d8b308af6a1ef484a5544dd1963) both read all 4,194,304 chunks on the first search. On repeats, both read activity only for candidates in the window. The new CLI also reuses the occupied slots in unchanged regions after checking each file’s metadata. This reduced median repeat time by 57% and read operations from 4,602 to 510.

| Windows CLI | First launch | Median repeat | Median repeat peak | Median repeat reads |
|---|---:|---:|---:|---:|
| Java 2.9 | 3,215 ms | 2,045 ms | 360.51 MiB | 21.13 MiB |
| Previous Rust | 42,826 ms | 374 ms | 9.84 MiB | 56.12 MiB |
| Current Rust | 37,829 ms | 161 ms | 9.77 MiB | 40.14 MiB |

All 21 outputs matched independently calculated positions. Both Rust executables came from Windows x64 ZIPs built with `scripts/package.ps1`. We used one PC, JDK 24, one worker and one writer, a separate empty application cache per program and six repeats in all six launch orders. Windows file caching stayed enabled. All 4,097 input files retained their hashes and timestamps.

```powershell
./scripts/benchmark.ps1 @bench -BaselineRust $before -ReuseQueryCache -Query 'xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68 AND InhabitedTime < 1200'
```

With a fresh application cache on **every** launch, the same query took a median 1,555 ms in Rust and 1,894 ms in Java at 24 workers. At 32 workers Rust took 1,368 ms and 23.58 MiB, compared with 1,913 ms and 412.50 MiB in Java. Both used one writer on an Intel Core i9-14900K. All 28 CSVs matched, including warmups. Windows recorded 16,433 MiB of reads per Rust process and 21 MiB for Java. A slower drive or a cold Windows file cache could change the result.

To repeat the fresh-cache comparison, set `$bench.Threads` to 24 or 32 and run the same command without `-BaselineRust $before` or `-ReuseQueryCache`.

### Misplaced chunks

The [updated Windows CLI](https://github.com/vetoul/mca-selector-rust/commit/67f3c8dcb8839cc6e84162686d14fbe62fa5b2cb) rechecks misplaced records individually. In a generated 262,144-chunk world, two records traded slots in every region. The [previous package](https://github.com/vetoul/mca-selector-rust/commit/f7f7b3e9c3468bdf6f784af600098a7e191b0de7) had to reread all 256 regions in full on each search.

| Windows CLI | First launch | Median repeat | Median repeat peak | Median repeat reads |
|---|---:|---:|---:|---:|
| Java 2.9 | 2,021 ms | 1,997 ms | 353.77 MiB | 21.13 MiB |
| Previous Rust | 1,145 ms | 1,148 ms | 6.99 MiB | 1,027.00 MiB |
| Updated Rust | 1,190 ms | 129 ms | 7.68 MiB | 43.11 MiB |

The first Rust search still checked all saved positions. All 21 CSVs matched 1,010 independently calculated slots for the activity query above. All 257 inputs kept their hashes and timestamps. The [benchmark script](https://github.com/vetoul/mca-selector-rust/blob/67f3c8dcb8839cc6e84162686d14fbe62fa5b2cb/scripts/benchmark_misplaced.py) creates a disposable world, uses one worker and one writer and runs all six launch orders after the first search. Use the two packaged CLIs, Java 2.9 on JDK 24 and a new output folder.

```powershell
python scripts/benchmark_misplaced.py $after $before $jar target/misplaced-results --side 16
```

### First filter after rendering

On 147,456 generated terrain chunks, [rendering now verifies coordinates](https://github.com/vetoul/mca-selector-rust/commit/cfe05dca19c402123d46bb5d7f9e056bc117925d). The mixed filter above could skip 135 of 144 regions. Both builds produced identical tiles and all 1,010 expected positions. Filter reads fell from 578 to 40 MiB.

| Workers | [Previous filter](https://github.com/vetoul/mca-selector-rust/commit/f368c0a206e28af8e4ac9583d02e0a4bd9046c79) | Updated filter | Previous render + filter | Updated render + filter |
|---|---:|---:|---:|---:|
| 1 | 989 ms | 116 ms | 7,693 ms | 6,962 ms |
| 4 | 380 ms | 69 ms | 2,929 ms | 2,399 ms |

Each pair ran `-m cache` then `-m select` with the Windows desktop executable in command mode, one writer and a fresh application cache. We alternated builds using the same CPU affinity, one warmup, six timed pairs per build at one worker and ten at four. Each column reports its own median. Rendering varied widely. In the first four-worker batch, another validation process ran concurrently and the combined median **increased** from 2,996 to 4,274 ms. The table uses a separate four-worker run with no concurrent tests.

### Clearing entities

On a [1.16 region](testing.md) with 1,024 chunks, the packaged Rust CLI and Java 2.9 both removed 140 entities from 76 chunks. Every other NBT tag survived, including all 635 spawn placeholders. With one worker and one writer, Rust took **122 ms** and peaked at **7.8 MiB** versus **4,669 ms** and **227 MiB** for Java on JDK 24. These are medians from six alternating pairs after one warmup each, with the same CPU affinity and a fresh copy per run. Times include startup and saving. Rust wrote a separate output world. Java edited its disposable copy in place.

On copies of the [MCWorldLib sample](testing.md), `DeleteEntities=1` removed 395 entities, preserved the other tags in all 201 entity records and left 1,967 terrain records intact. The [updated CLI](https://github.com/vetoul/mca-selector-rust/commit/b24c56623c9e8d8b308af6a1ef484a5544dd1963) avoids building a full NBT tree for most chunks with no entities and limits read-ahead when files store chunks in different orders.

Compared with [the previous CLI](https://github.com/vetoul/mca-selector-rust/commit/cfe05dca19c402123d46bb5d7f9e056bc117925d), the median fell from 536 to 278 ms with one worker and from 305 to 150 ms with four. Four-worker peak memory rose from 11.7 to 12.2 MiB. Both read about 14.9 MiB. Each CLI used `cargo build --release --locked --no-default-features`, one writer, the same four CPU cores, one warmup and eight timed runs per worker count, in alternating order. All 36 outputs passed independent NBT checks.

## Editing large block palettes after Preview 22

The [updated editor](https://github.com/vetoul/mca-selector-rust/commit/7c042447c70eb7d5e3f247f0ce8fff100747504a) moves unchanged block states into the new palette once every packed index passes validation. This avoids copying each retained property. The [previous build](https://github.com/vetoul/mca-selector-rust/commit/cc7bee816bf448d51539c2df647ef96f4afaa443) already preserved the same values.

| Workload | Updated Rust | Previous Rust | Java 2.9 |
| --- | ---: | ---: | ---: |
| 64 chunks with buttons, plates and candles | 1,856 ms / 17.79 MiB | 2,013 ms / 17.79 MiB | 33,339 ms / 969.96 MiB |
| 64 chunks with 973 states per section | 569 ms / 10.99 MiB | 683 ms / 10.87 MiB | 2,358 ms / 429.87 MiB |
| One section with 973 states | 42.1 ms / 9.56 MiB | 38.2 ms / 9.70 MiB | 1,556 ms / 166.28 MiB |
| One section with 4,094 states | 57.5 ms / 14.29 MiB | 60.3 ms / 14.36 MiB | 1,637 ms / 174.13 MiB |

Each cell shows median time and median peak working set on the same Windows PC. Each program had one warmup and six measured runs in rotating order, with one processing thread and one writer. Inputs were identical temporary copies. Times include startup and writing. The single 973-state edit was slower in the new build. Across 64 chunks it took 17% less time. Peak memory changed little between Rust builds.

The [controls test](#buttons-pressure-plates-and-candles-after-preview-22) found 3,584 complete states and 1,792 matching updates in both Rust outputs. Java wrote each material name but omitted its properties. The [palette test](https://github.com/vetoul/mca-selector-rust/blob/f0aa9e20d39cfd840e9d99bc7604200e62ce9c28/scripts/benchmark_palettes.py) replaced stone with dirt and checked every position, including 262,144 positions per 64-chunk run. All timed palette runs passed. Two additional inputs used 1,297 and 4,096 states. Both Rust builds passed. The Java outputs had four incorrect positions and an out-of-range index respectively. These cases are excluded from timings.

```powershell
python scripts/benchmark_palettes.py $before $after $jar palettes.csv
python scripts/benchmark_palettes.py $before $after $jar wire.csv --case wire --chunks 64
python scripts/benchmark_controls.py $after $jar controls.csv --previous $before --chunks 64 --cycles 2
```

## Buttons, pressure plates and candles after Preview 22

A [generated region](https://github.com/vetoul/mca-selector-rust/blob/3d829a322660929606bff91c065673927ac66781/scripts/benchmark_controls.py) contains 64 Java Edition 1.20.1 chunks with dense palettes. Each command changed the same 3,584 blocks. The checks require each target name, then count exact saved properties and existing scheduled updates that point to the new material with the original position, delay and priority.

| Windows x64 build | Median time | Median peak working set | Complete states | Matching updates |
| --- | ---: | ---: | ---: | ---: |
| Java 2.9 | 33,143 ms | 968.79 MiB | 0 | 0 |
| Preview 22 | 2,021 ms | 17.72 MiB | 0 | 0 |
| [Rust development build](https://github.com/vetoul/mca-selector-rust/commit/cc7bee816bf448d51539c2df647ef96f4afaa443) | 2,004 ms | 17.92 MiB | 3,584 | 1,792 |

The first two builds omitted the properties. Minecraft defaults can happen to match some original values. This test counts explicit saved data before gameplay. The development build also preserved every unrelated block update. Separate [game tests](testing.md#block-edits-and-minecraft-compatibility) check the states after Minecraft reads and saves the chunks.

Each process used one processing thread and one writer on the same i9-14900K PC. Java 2.9 ran on JDK 24.0.2 with a 2 GiB heap limit. Every trial began with an identical temporary copy. Java edited that copy in place and Rust wrote a new world. Times include launch and writing, and exclude input preparation and output checks. After one warmup each, we rotated the starting program over six measured runs per build. The small timing difference between the Rust builds is within the observed variation.

```powershell
python scripts/benchmark_controls.py $after $jar controls.csv --previous $before --chunks 64 --cycles 2
```

## Finding border chunks after Preview 20

The `Border = 3` filter selected the 1,016 non-corner edge chunks of a 256 × 256 square. The new scan uses region headers to skip fully surrounded chunks when both possible border values give the same result for the complete filter.

| Windows x64 CLI | Median time | Range | Median peak working set | Median bytes read |
| --- | ---: | ---: | ---: | ---: |
| Java 2.9 | 3,604 ms | 3,031–5,893 ms | 619.13 MiB | 21.16 MiB |
| [Rust before](https://github.com/vetoul/mca-selector-rust/commit/1e3a3f38bd3307c086ac53905c716741f97f34f4) | 444 ms | 339–752 ms | 6.39 MiB | 256.75 MiB |
| [Rust after](https://github.com/vetoul/mca-selector-rust/commit/3958090cb4d942e71b550d95e140d8e1bcb5ab87) | 69 ms | 53–125 ms | 6.46 MiB | 4.45 MiB |

Each run launched a fresh process on the same i9-14900K PC with one processing thread and one writer. The test used Oracle JDK 24.0.2 and both packaged Rust console executables. After one warmup per program, all six execution orders ran once. All 21 CSVs matched the independently calculated perimeter. The 64 region hashes stayed unchanged. Read sizes come from Windows process I/O counters. They do not measure physical disk traffic. These results include startup and apply to this dense generated world.

To repeat, set `$before` and `$after` to the two packaged CLI paths and `$jar` to the original 2.9 JAR. Use fresh output folders. The literal `full` gives both readers the same completion status.

```powershell
& $before -m fixture --side 8 -o target/border-input
& $before -m change -w target/border-input --fields "Status='full'" -o target/border-world
./scripts/benchmark.ps1 -World target/border-world -Query 'Border = 3' -Threads 1 -WriteThreads 1 -Runs 6 -Jar $jar -BaselineRust $before -Rust $after
```

A separate Rust run with two processing threads and one writer checked a generated 2,048 × 2,048 square. It found all 8,188 perimeter chunks in 747 ms, the four corners in 218 ms and the other 8,184 edge chunks in 244 ms. Each process peaked below 8.5 MiB. These are single observations. All coordinates matched and all 4,096 region sizes and modification times were unchanged.

## Reading desktop settings after Preview 20

The editor now reads six preferences in one read-only transaction before opening the window. Previously it opened the database six times. These timings cover SQLite reads only, excluding JSON parsing, recent worlds and window creation.

| Other saved views | Previous median | Current median | Previous p95 | Current p95 |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 2.75 ms | 0.45 ms | 3.74 ms | 0.68 ms |
| 4,096 | 2.19 ms | 0.38 ms | 2.82 ms | 0.48 ms |

An optimized Windows test harness alternated the [previous reader](https://github.com/vetoul/mca-selector-rust/blob/93874a2/rust/src/preferences.rs) and the new reader against the same temporary file. Each database held all six keys, including a 1,400-byte map setting. Additional dimension rows held 1 KiB each. After six warmup pairs, all 46 measured pairs per database returned identical values.

## Editing long scripts after Preview 20

Undo now stores only the text needed to reverse each change. On a 63,000-byte field of repeated `界` characters, 64 backspaces left 192 bytes of text in the undo history. The [previous implementation](https://github.com/vetoul/mca-selector-rust/commit/f061f75) kept 1,005,336 bytes and only 16 undo steps. These counts exclude allocator and bookkeeping overhead.

| Field and operation | Previous | Current |
| --- | ---: | ---: |
| 64,000 ASCII characters, append one character | 11.36 µs | 0.04 µs |
| 21,000 Chinese characters, backspace at end | 8.49 µs | 0.17 µs |
| 21,000 Chinese characters, backspace in middle | 19.99 µs | 1.94 µs |
| 120 ASCII characters, backspace at end | 0.08 µs | 0.09 µs |

These are buffer operations on Windows, excluding event delivery, highlighting and painting. A single optimized Rust harness alternated both implementations for 20 rounds after warmup. The table shows median time per edit over batches of 20 fields with 64 edits each, or 250 fields with 48 edits for the short case. Each field reserved space for the appended characters. The harness checked the resulting length and exercised undo outside the timed interval.

## Finding dimensions after Preview 20

These Windows medians cover only the time to list dimensions. The [optimized Rust build](https://github.com/vetoul/mca-selector-rust/commit/9908bcf), Java 2.9 and [patched Java](https://github.com/Querz/mcaselector/pull/649) returned the same folder names on every run.

| Overworld region files | Dimensions | Rust | Java 2.9 | Patched Java |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 3 | 0.47 ms | 0.78 ms | 0.78 ms |
| 1,024 | 3 | 0.42 ms | 2.65 ms | 2.66 ms |
| 1,024 | 35 | 2.01 ms | 66.53 ms | 6.99 ms |
| 4,096 | 35 | 4.30 ms | 723.66 ms | 41.05 ms |

Each temporary save had an Overworld, `DIM-1`, `DIM1` and optionally `DIM2` through `DIM33`. Each extra dimension held one region file. Every file contained an empty 8 KiB header. Three long-lived processes took turns on the same tree in all six orders, with six warmups and 18 timed calls per implementation. The largest case varied widely. Rust ranged from 3.5 to 28.9 ms and Java 2.9 from 422 to 1,914 ms.

Rust’s `DimensionList::discover` looks for region directories and defers reading filenames until a dimension opens. Java’s `FileHelper.detectDimensionDirectories` checks for matching filenames. Java 2.9 repeats the Overworld scan for each numbered folder. The patch checks the candidate folder instead. An empty region directory can appear in Rust even when Java omits it. These figures exclude process startup, chunk indexing and drawing.

## Windows Preview 20

The archived Windows ZIP matched the tested package. These measurements used one Windows PC with a Core i9-14900K, an RTX 4090 and Java 24.0.2. The CLI tests used the extracted binaries. The desktop tests used an optimized test build from the same [source revision](https://github.com/vetoul/mca-selector-rust/tree/0a9e4c419fafd7228ec64bd8046c426ca977216b).

| Workload | Preview 20 | Preview 19 | Java 2.9 |
| --- | ---: | ---: | ---: |
| [Circle query in a 2,097,152-row CSV](#large-selection-files-after-preview-19) | 129.79 ms / 7.07 MiB | 309.45 ms / 7.04 MiB | 4,511.69 ms / 426.22 MiB |
| [Edit with 973 block states](#replacing-blocks-in-large-palettes-after-preview-19) | 62.54 ms / 9.62 MiB | 140.33 ms / 9.49 MiB | 1,649.51 ms / 168.90 MiB |
| Edit with 4,094 block states | 80.62 ms / 14.27 MiB | 1,191.15 ms / 14.17 MiB | 1,678.10 ms / 175.13 MiB |

Each cell gives median launch-to-exit time and median peak working set. We ran a warmup and all six launch orders with one processing worker and one writer. All three selected the same 25,453 positions on the 4,194,304-chunk world. The palette checks compared all 4,096 positions per edit. These are small edits where startup can dominate.

A separate [slab and fence edit](#slab-and-fence-edits-after-preview-19) took 574 ms in Preview 20, 541 ms in Preview 19 and 526 seconds in Java. Each program changed the names at 13,816 positions. Only Preview 20 retained the original properties at all 13,816. Each program had one warmup and six timed runs with rotated launch order on disposable copies.

### Moving around the map

We used the [same 13 stops](#java-29-and-gpui-on-the-same-route) on 147,456 generated chunks, six alternating launch pairs and 12 workers. Times cover the waits for hidden windows to draw and exclude monitor presentation. At six logical pixels per chunk, Rust used 512-pixel tiles and Java used 256-pixel tiles. One Java draw required a retry.

| Application | Median first trip | Median of 42 repeats | Repeat p95 | Median peak working set |
| --- | ---: | ---: | ---: | ---: |
| Preview 20 | 1,005 ms | 11.77 ms | 22.20 ms | 214 MiB |
| Java 2.9 | 12,923 ms | 669.84 ms | 2,202.80 ms | 652 MiB |

The separate one-region comparison matched all 175 tile pairs pixel for pixel across five zoom levels. Each of five sessions used two warmups and five timed pairs per level. Rust had a lower median in 24 of 25 session and zoom combinations. At eight blocks per pixel one session took 151 ms in Rust and 102 ms in Java. Including that session, the medians across the five session results were 29 ms and 67 ms respectively. Timings vary with system load.

## Replacing blocks in large palettes after Preview 19

A single block ID can have many states, such as redstone wire with different connections and power levels. The editor now looks up complete states and compares their NBT before merging them. States that contain empty lists keep separate entries so the saved element types survive.

The table shows median elapsed time for a `stone=dirt` edit in one generated 4,096-block section. Both Rust builds used `cargo build --release --locked --no-default-features`. Every launch included startup and writing the result. Each process used one worker and one writer on the same Windows PC. Java 2.9 used JDK 24.0.2 with a 512 MiB heap limit and edited a fresh copy in place. Rust read the same input bytes and saved a new copy.

| States in the input | [Rust fa148e8](https://github.com/vetoul/mca-selector-rust/commit/fa148e82d459850f5a11fc2922ac1333173cd631) | [Rust 7efbb34](https://github.com/vetoul/mca-selector-rust/commit/7efbb34a313559f8297c3fc911ece50c403705d6) | Java 2.9 |
| --- | ---: | ---: | ---: |
| 16, synthetic sensors and stone | 45.74 ms | 46.32 ms | 1,560.77 ms |
| 973, redstone wire and stone | 141.06 ms | 63.05 ms | 1,629.34 ms |
| 4,094, synthetic sensors and stone | 1,201.82 ms | 100.39 ms | 1,701.15 ms |

Each row includes 12 timed runs per build across two sessions. Each session began with a warmup per program and used all six launch orders. An independent reader checked every position and property after each run. For the largest palette, median peak working sets were 14.24 MiB, 14.19 MiB and 173.84 MiB respectively. The small sample showed no clear speed change. The new Rust build was about 2.2× faster than the previous build for the wire sample and 12× faster for the largest palette.

These are single-section CLI timings on a shared PC. Startup can dominate a short edit. All samples were retained, including a 2,462 ms run in the new build on the largest palette (range 64–2,462 ms) and an 8,535 ms Java wire edit. The median does not predict worst-case latency or full-world throughput.

Two additional cases checked correctness only. Both Rust builds passed on both attempts. Java 2.9 left four stone positions unchanged with a 1,297-state, 11-bit palette. With all 4,096 slots occupied, its output contained a block index outside the palette. Neither case contributes to the timing table.

Run the following twice with distinct CSV paths to repeat the comparison. It needs Python 3.10+, NumPy and nbtlib. All world files are temporary.

```powershell
python scripts/benchmark_palettes.py PREVIOUS_CLI CURRENT_CLI MCA_SELECTOR_2.9.jar results.csv
```

## Large selection files after Preview 19

The editor now reads numeric coordinates directly from the CSV file buffer. Rows split across buffers and rows with extra whitespace use the existing text parser. Both paths check the coordinates against the named region.

We scoped a circle search to a **2,097,152-row CSV** on a generated world of 4,194,304 chunks. Each program selected the same 25,453 positions. The medians include startup, reading the CSV, finding the matches and writing the result.

| Windows x64 program | Rows grouped by region | Rows interleaved across regions | Median peak working set, grouped |
| --- | ---: | ---: | ---: |
| [Rust 9f7308f](https://github.com/vetoul/mca-selector-rust/commit/9f7308f95ab2bb25c294d7db3d2c2cc7dae513bb) | 119.81 ms | 137.24 ms | 7.07 MiB |
| [Rust fbc019d](https://github.com/vetoul/mca-selector-rust/commit/fbc019dda8c57c4d63f0680d96c257265541cf5d) | 301.58 ms | 301.14 ms | 7.05 MiB |
| Java 2.9 | 3,959.99 ms | 4,230.05 ms | 424.17 MiB |

Both files contain the same checkerboard selection with Windows line endings. The second file visits each of the 4,096 regions 32 times. All 42 outputs, including warmups, matched coordinates computed independently. Memory use was similar between Rust builds. Timings varied on the shared PC. One grouped run of the new reader took 293 ms and one interleaved Java run took 14.97 seconds. The medians include both outliers.

We used one worker, one writer and one warmup per program, then ran all six launch orders on the same Windows PC. Both Rust CLIs came from local ZIPs built with the [precompiled adapter](development.md#optional-groovy-precompilation). Java used JDK 24.0.2 with a 512 MiB heap limit. For the [generated 64 × 64 fixture](testing.md#run-the-optional-windows-tests), run the following with Python 3.10+, nbtlib and NumPy.

```powershell
python scripts/benchmark_csv.py $world $previous $cli $jar grouped.csv
python scripts/benchmark_csv.py $world $previous $cli $jar interleaved.csv --interleaved
```

## Radius previews in Preview 25

On a generated world with 4,194,304 chunks, [181ea19](https://github.com/vetoul/mca-selector-rust/commit/181ea198114cc13be7f0af7fab47671cb3e693c6) drew the first matching chunks near the center of the map while the search continued. [9c08ea0](https://github.com/vetoul/mca-selector-rust/commit/9c08ea0e43e81b7bd5a041e7dfceed293eaa41ad) waited for the full selection. Both produced the same selections and identical maps after completion, undo and redo.

| Desktop query | Radius | First highlight | Previous full scan | New full scan | New cached search |
| --- | ---: | ---: | ---: | ---: | ---: |
| `InhabitedTime < 1200` | 1 | 3.66 ms | 1,781.94 ms | 1,732.42 ms | 7.16 ms |
| `xPos < -128` | 128 | 32.83 ms | 1,681.71 ms | 1,752.66 ms | 8.66 ms |

Peak working sets changed by less than 1 MiB in both searches. The radius 128 scan took 4.2% longer to finish. A second series pinned to eight performance cores showed a 10.0% increase at radius 128 and a 0.5% decrease at radius 1.

These are medians from six alternating pairs after warmup on Windows x64, with fresh application caches and the Windows file cache left in place. Timings include GPUI drawing in a hidden window and exclude screenshot readback. For the [64 × 64 fixture](testing.md#run-the-optional-windows-tests), set `MCA_SELECTOR_BENCH_WORLD` to its absolute path and `RAYON_NUM_THREADS` to 8. Run the command below separately for `search_radius_one` and `search_radius`. Each revision includes both tests. For radius 128, the new test times the highlighted side of the boundary at region (−1, 0).

```powershell
cargo test --release --locked --bin mca-selector desktop::preview_jump::search_radius_one -- --exact --ignored --nocapture
```

### Switching from activity to coordinates

Once a full search verifies every stored X and Z coordinate in the open world, the editor can answer a [coordinate search](https://github.com/vetoul/mca-selector-rust/commit/e23f026e8ebdf2d7af901a20c7c1a9a1a3e396b8) from the same index. A misplaced or missing coordinate prevents this shortcut. The editor checks the world for changes before returning a selection.

On the same generated 4,194,304-chunk world, we ran `InhabitedTime < 1200`, then timed the first `xPos < -128` search with radius 128. The table includes expansion and excludes drawing. Each run checked every region mask before and after expansion. Both versions selected 2,097,152 chunks and the new index retained 160 KiB less.

| Cache available | [Previous](https://github.com/vetoul/mca-selector-rust/commit/e530b6a1563429d6e6567c90cfeeabb575886870) | With verified coordinates |
| --- | ---: | ---: |
| Memory and SQLite | 17.01 ms | 4.90 ms |
| Memory only | 1,268.71 ms | 7.56 ms |

These are medians of six alternating Windows x64 pairs after warmup. Each process started with a fresh profile and eight Rayon workers. The initial activity search still took about 1.3 seconds. To check the new path with both cache settings, set `MCA_SELECTOR_SCALE_FIXTURE` to the same 64 × 64 fixture and `RAYON_NUM_THREADS` to 8.

```powershell
cargo test --release --locked --no-default-features --lib time_axes_after_activity -- --ignored --nocapture
```

### Command line comparison with Java 2.9

On the 12 × 12 terrain fixture, six alternating pairs after warmup included startup and CSV output. All 28 outputs matched independently calculated coordinates. CSV expansion can include empty positions. Both programs used one worker and one writer because a preliminary four-worker Java run omitted 126 positions. Java 2.9 predates the [parallel merge fix](https://github.com/Querz/mcaselector/pull/636).

| Query | Radius | Positions | Rust time / peak | Java time / peak |
| --- | ---: | ---: | ---: | ---: |
| `InhabitedTime < 1200` | 1 | 22,710 | 462.48 ms / 7.62 MiB | 2,652.40 ms / 715.45 MiB |
| `xPos = 0 AND zPos = 0` | 128 | 51,713 | 616.18 ms / 7.55 MiB | 894.76 ms / 171.56 MiB |

Run [benchmark.ps1](https://github.com/vetoul/mca-selector-rust/blob/181ea198114cc13be7f0af7fab47671cb3e693c6/scripts/benchmark.ps1) with `-World target/terrain12 -Jar $jar -Rust $cli -Threads 1 -WriteThreads 1 -Runs 6` and the matching `-Radius` and quoted `-Query` from the table.

## Radius searches within a selection after Preview 19

A radius search now discards out-of-scope regions as it builds the result. Large searches can skip gaps between eligible regions. At radius 44 or more, a match anywhere in a 32 × 32 region covers all its chunks. If every requested region has a match, the editor can use the requested masks directly.

| Layout | [Before](https://github.com/vetoul/mca-selector-rust/commit/39fe907206920a707a6bda6d54a71a6629c54200) | With early clipping |
| --- | ---: | ---: |
| Scattered regions | 619.3 ms / 74.6 MiB | 316.9 ms / 16.3 MiB |
| Contiguous regions | 275.9 ms / 10.4 MiB | 270.7 ms / 10.2 MiB |

Each generated world had 4,096 region files with one chunk each. In the scattered layout the files were 12 regions apart on both axes. The scope included six coordinates per file. Five were within the radius of 128, including the point 128 chunks west and eight south of a match. The point one chunk farther south was outside. The contiguous case used whole regions as the scope. Both commands save empty coordinates inside the scope. The desktop restricts the result to generated chunks.

The Windows x64 CLI timings include startup, file reads and CSV output. The table shows median elapsed time and median peak working set across 12 runs per build per layout after one warm-up. All 52 output files matched the independently computed CSV bytes. The input files stayed unchanged. Contiguous timings overlapped, so the small difference there is inconclusive.

In separate [hidden GPUI tests](testing.md#desktop-workflows) on 4,194,304 generated chunks with 12 workers, expanding `xPos < -128` by 128 selected 2,097,152 chunks. The first run took 2,378 ms. The next five expansions with a cached index had a median of 13.64 ms through redraw. Growing `InhabitedTime < 1200` by one selected 640,985 chunks, taking 3,526 ms initially and a median of 16.56 ms with the cached index. Both tests checked every selected coordinate and the map after undo and redo. These runs timed the revised desktop build only.

Build both CLIs using `cargo build --release --locked --no-default-features`. Run the following with Python 3.10+, NumPy and nbtlib. The script generates temporary worlds, alternates launch order and uses one worker and one writer.

```powershell
python scripts/benchmark_radius.py $before $after radius.csv --cycles 6
```

## Changing a single property on cave blocks

Run `python scripts/benchmark_materials.py $cli $jar $assets cave.csv --cave` with a new CSV path and the [rust-anvil fixtures](testing.md#public-anvil-fixtures). Both programs receive the same six rules on fresh copies of `r.8.-9.mca`. They waterlog 439 amethyst clusters and buds, set the age of nine cave vines to 11 and move one grindstone from floor to ceiling. Each run uses one processing thread and one writer. Run zero warms up both programs. Subsequent runs alternate the order. Time includes process startup and the save. Java 2.9 rewrites its copy in place and Rust writes a separate output.

All 449 blocks keep their original names, so checking only the names would miss a skipped edit. The script requires each requested property to change and reports how many blocks also retain their other properties, such as facing or berries. Outside the timed interval it checks the Rust output against every block in the 44 edited chunks and verifies the timestamps and the original bytes of the other 980 records.

## Keeping crops mature during block replacements

We changed 58 wheat plants to carrots and 56 melon and pumpkin stems to potatoes in a [public region](testing.md#public-anvil-fixtures) with 1,024 chunks. Every target started at age 7. All three programs changed all 114 names. Only the [updated Rust build](https://github.com/vetoul/mca-selector-rust/commit/8d5351fb581bb145712feba05e86463dc22587a8) also preserved the ages.

| CLI | Median time | Range | Median peak working set | Complete states |
|---|---:|---:|---:|---:|
| Updated Rust | 335 ms | 303–346 ms | 11.74 MiB | 114/114 |
| [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/cb102998415de3ab89245686225382b92fdecb6d) | 330 ms | 305–351 ms | 11.64 MiB | 0/114 |
| Java 2.9 | 140.7 s | 132.2–142.9 s | 879.89 MiB | 0/114 |

The two Rust timing ranges overlap. The [benchmark](https://github.com/vetoul/mca-selector-rust/blob/8d5351fb581bb145712feba05e86463dc22587a8/scripts/benchmark_materials.py) checks the exact output states after each run, outside the timed interval. Each program ran once for warmup and three times in rotating order on identical temporary copies, using one processing thread, one writer and the same eight logical processors. Java used JDK 24.0.2 with a 2 GiB heap limit and edited its copy in place. The packaged Rust CLIs wrote new worlds. The timings include startup and writing.

```powershell
python scripts/benchmark_materials.py $cli $jar $assets crops.csv --previous $previous --crops
```

## Slab and fence edits after Preview 19

We changed smooth stone and prismarine brick slabs to quartz slabs and oak fences to spruce fences in 1,024 chunks from a [public rust-anvil region](testing.md#public-anvil-fixtures). All three programs changed the requested block names at all 13,816 positions. The final column counts positions that also kept every original property, including slab height, waterlogging and fence connections. The input included 978 double slabs.

| CLI | Median time | Range | Median peak working set | Complete states preserved |
| --- | ---: | ---: | ---: | ---: |
| [Rust 6872d8e](https://github.com/vetoul/mca-selector-rust/commit/6872d8ee61b5df02ddb0aa824b597aa7de2c93dd) | 554.1 ms | 544.4 ms – 639.4 ms | 12.3 MiB | 13,816 |
| Preview 19 | 533.4 ms | 531.8 ms – 656.0 ms | 12.2 MiB | 0 |
| Java 2.9 | 360.7 s | 343.3 s – 364.5 s | 881.9 MiB | 0 |

These times describe one three-rule edit with different outputs. [Java 2.9](https://github.com/Querz/mcaselector/blob/88884a9b41dc834189eb90a872388fb226d77985/src/main/java/net/querz/mcaselector/version/java_1_18/ChunkFilter_21w43a.java#L148) calls `String.matches` for each rule inside the loop over block positions. [Rust](https://github.com/vetoul/mca-selector-rust/blob/6872d8ee61b5df02ddb0aa824b597aa7de2c93dd/rust/src/blocks.rs#L437) looks up the rule once per palette entry. Other operations have different costs.

Each CLI ran once to warm up and three times for measurement on the same Core i9-14900K Windows PC. We rotated launch order, used one worker and one writer, and timed process launch through exit. Java edited a fresh temporary copy in place. Both packaged Rust CLIs wrote a separate output from identical copies. An independent Python reader checked the target positions after each run. Java used JDK 24.0.2 with a 2 GiB heap limit. An earlier 512 MiB trial timed out during warm-up at 180 seconds and is excluded.

To repeat with Python 3.10+, nbtlib 2.0.4 and NumPy, supply the pinned assets directory and a new CSV path. Run zero contains the warm-ups.

```powershell
python scripts/benchmark_materials.py $cli $jar $assets materials.csv --previous $preview19
```

## Windows Preview 19

We compared the Windows x64 build with Java MCA Selector 2.9 on the same Core i9-14900K and RTX 4090 PC. Each comparison used the same source data and worker counts. The tables report medians except for the 95th percentile (p95). All world edits used temporary copies.

### Map responsiveness

| Application | First trip | Repeat trip | Repeat p95 | Peak working set |
| --- | ---: | ---: | ---: | ---: |
| Preview 19 | 976.3 ms | 10.8 ms | 11.8 ms | 216.5 MiB |
| Java 2.9 | 9,022.1 ms | 651.9 ms | 802.1 ms | 645.8 MiB |

The [13-stop panning test](#java-29-and-gpui-on-the-same-route) used 147,456 generated chunks, 12 workers and fresh caches. We alternated launch order across six pairs and measured six first trips and 42 repeats per application. Times sum the waits for each map draw and exclude monitor presentation. Both hidden views used six logical pixels per chunk. At that zoom Rust renders 512 × 512 terrain tiles and Java renders 256 × 256. Frame checks compared repeated draws within each app. Two Java draws needed a retry after their tiles reported that they were ready.

### Command line

| Task | Preview 19 time / memory | Java 2.9 time / memory |
| --- | ---: | ---: |
| 16 circles over 4,194,304 chunks | 64.0 ms / 6.2 MiB | 2,823.1 ms / 566.5 MiB |
| Filter script on 16,384 generated chunks | 322.8 ms / 7.8 MiB | 3,841.4 ms / 270.1 MiB |
| Filter script on 2,048 chunks from public saves | 391.2 ms / 11.9 MiB | 4,597.6 ms / 357.3 MiB |
| Edit terrain, entities and points of interest in 4,096 chunks | 603.2 ms / 11.0 MiB | 6,311.3 ms / 289.2 MiB |

The table gives median launch-to-exit time and median peak working set. Each tool had one warmup. The [circle query](#position-filters-after-preview-17) used one worker, four writers and six timed runs per program. It matched 27,216 positions without needing to decode terrain. In the same run Preview 18 took 314.4 ms and used 14.6 MiB.

The [script filters](https://github.com/vetoul/mca-selector-rust/blob/a638bb8c2b5c2a5aae7ef79cd616e00a4433d167/scripts/benchmark_scripts.py) and [three-layer edit](https://github.com/vetoul/mca-selector-rust/blob/a638bb8c2b5c2a5aae7ef79cd616e00a4433d167/scripts/benchmark_layer_edits.py) used one worker, one writer and four timed runs per program with rotated launch order. Rust used the native script engine. The filters matched 1,634 and 896 chunks respectively. With the optional external Groovy runtime, Preview 19 took 2,571 ms and 2,538 ms on those same filters. These times include starting the JVM.

For the edit, Java changed its temporary input in place and Rust wrote a separate copy. The verifier compared all 12,288 edited records with independently computed values.

## Windows preview 18

Preview 18 selected chunks in 16 circles across a **4,194,304-chunk world in 207 ms**. Preview 17 took 407 ms and Java 2.9 took 1,202 ms. All three returned the same 27,216 CSV rows. On the [MCWorldLib sample](testing.md#imports-and-split-worlds), filtering for diamond ore and at least one entity returned the same 100 rows.

| Selection | Preview 18 ms / MiB | Preview 17 ms / MiB | Java 2.9 ms / MiB |
|---|---:|---:|---:|
| 16 circles | 207.43 / 13.05 | 406.99 / 15.41 | 1,202.38 / 568.12 |
| Diamond ore and entities | 128.76 / 14.41 | 210.14 / 16.69 | 1,037.24 / 395.55 |

The Windows x64 CLIs ran on the same Core i9-14900K system described below. Each comparison used fresh outputs, one processing worker, four writers and all six launch orders after a warmup. The table gives median elapsed time from launch through exit and median peak working set sampled every 5 ms. All 42 CSVs matched their reference rows after sorting. These figures measure the two specific filters. The circle filter can skip reading terrain. Use the [16-circle command](#position-filters-after-preview-17) and the [mixed filter command](#mixed-entity-and-terrain-filters-after-preview-17) with `Palette contains "diamond_ore" AND #Entities > 0`.

The [workstation test](#workstation-edits-after-preview-17) filled 512 cauldrons and kept 4,096 workplace records in 166.44 ms. The earlier Rust build with claim preservation took 237.70 ms. The 128-chunk comparison with Java took 95.21 ms in preview 18, 97.09 ms in the earlier Rust build and 3,751.46 ms in Java 2.9. All three produced the expected blocks and site records. One short process finished before the first memory reading, so these trials omit memory figures.

The [hidden desktop test](#zooming-during-a-scan) requested detail during an activity scan. After two warmups, the four center tiles reached full resolution in a median 19.36 ms on 4,194,304 single-state chunks and 20.95 ms on 2,166,784 terrain chunks. The slowest of seven timed jumps on each world took 50.93 and 54.20 ms respectively. These are application timings before monitor presentation. The single-state median was slower than the previous release’s separate run.

## Shifted imports after preview 18

Moving 16,384 terrain chunks by 13 chunks east and 17 north took **113 ms** with the Windows build from `f95ebde`. The previous Rust build took 162 ms and Java 2.9 took 1,246 ms. Simple chunks now keep their original NBT bytes apart from the two coordinates. Chunks with entities, ticks or populated structures use the full relocation code.

| Source | Rust ms / MiB | Rust `b97f3d2` ms / MiB | Java 2.9 ms / MiB |
|---|---:|---:|---:|
| 16,384 chunks | 112.98 / 19.35 | 161.92 / 23.96 | 1,246.12 / 666.96 |
| 8,192 chunks in shuffled physical order | 116.30 / 19.84 | 143.86 / 23.63 | 1,008.45 / 601.50 |

Generate a fresh folder with `-m fixture --terrain --side 4 -o Terrain`. Run `python scripts/benchmark_import.py NEW_CLI JAVA_2.9_JAR Terrain --baseline OLD_CLI --offset 13 -17` and repeat with `--sparse`. Medians include process startup and saving with four processing threads and two writers. Each program ran once to warm up and six times in rotating order. Each run got a fresh empty destination. Java edited that fixture in place and Rust wrote a separate copy. Verification checked destination slots, timestamps, translated coordinates, all remaining NBT and source hashes outside the timer. The new build ranged from 107 to 228 ms on the full fixture.

Separately, `cargo test --release --locked --test placement -- --ignored --nocapture` measures only in-memory placement. For 4,194,304 chunks at the same offset, skipping occupied destinations took 1.62 ms with region masks and 126.10 ms with the earlier per-chunk planner. Both produced the same 2,126,746 targets.

The hidden GPUI placement test moves **4,194,304 copied chunks** in 65,536 contiguous regions at three zoom levels. Combining neighboring markers cut median draw time from 15.77 to 0.41 ms at 0.0625 pixels per chunk and from 6.36 to 0.36 ms at 0.125. Detail zoom at 0.5 took 0.67 and 0.60 ms. Each median covers 13 draws after two warmups. These times exclude background counting and disk writes. At the widest zoom, the same 1,052,676 pixels remained highlighted with less overdraw. The other two frames matched pixel for pixel.

With an empty row and column between regions, the same test compares a cached marker image with individual GPUI rectangles. Median draw time fell from **14.96 to 1.68 ms** for overlapping markers, from **6.35 to 2.77 ms** for separated markers and from **4.98 to 2.76 ms** at fractional zoom. The test compares all pixels in the final frames, allowing one level of rounding per color channel.

Run `cargo test --release --locked --bin mca-selector drag_large_placement -- --ignored --nocapture` on Windows. Set `MCA_SELECTOR_DRAG_FRAMES` to a new directory to capture each zoom level.

### Repeated placement drags

Reusing vertical runs of copied regions reduced median draw time **53–79% on dense overviews** and **13–30% on scattered overviews** against `e4fb94d`. The cache retains up to 1.5 MiB of spans, clips them to each frame and streams overflow. Returning to detail zoom releases it.

| Layout | Pixels per chunk | Before (ms) | With cache (ms) |
|---|---:|---:|---:|
| Dense | 0.0625 | 1.269 | 0.269 |
| Dense | 0.125 | 0.660 | 0.308 |
| Scattered | 0.03125 | 2.751 | 1.933 |
| Scattered | 0.0625 | 3.529 | 3.024 |
| Scattered | 0.071 | 3.384 | 2.945 |
| Detail, cache disabled | 0.5 | 0.871 | 0.829 |

These are medians of 12 paired runs of the Windows test above, alternating which build went first on the same four logical processors. Each run timed 13 draws per layout after two warmups. All five overview rows improved in every pair. Detail improved in seven pairs. All six final PNGs matched byte for byte. Compare within this run because absolute timings varied between sessions. Drawing excludes GPU readback and monitor presentation.

## Zooming and recoloring after preview 18

On the same Windows PC, the first jump to full detail on a 2,166,784-chunk terrain map took a median **52 ms**, down from **89 ms** in preview 18. Changing the activity range over 24 visible regions went from 52 ms to 25 ms. The app can now stop obsolete reads within a region, start the new resolution while old jobs finish and reuse up to 1 MiB of raw overlay values.

| Hidden GPUI window | Preview 18 median / p95 (ms) | Development median / p95 (ms) |
|---|---:|---:|
| First zoom, 4,194,304 single-state chunks | 54.42 / — | 37.24 / — |
| Repeat zoom, same world | 19.11 / 38.27 | 17.95 / 33.47 |
| First zoom, 2,166,784 terrain chunks | 89.42 / — | 52.14 / — |
| Repeat zoom, same world | 21.02 / 36.41 | 19.14 / 33.71 |
| Change activity range, 147,456 terrain chunks | 51.52 / 65.56 | 24.87 / 36.76 |

The [zoom test](#zooming-during-a-scan) ran eight alternating pairs of launches per world with 12 Rayon threads and fresh SQLite caches. First zooms have eight samples per build. Repeat figures pool seven measurements per launch after two warmups. Individual timings overlap. The timer ends at the completed draw, before monitor presentation.

The range test used the [panning fixture](#panning-back-over-recently-viewed-terrain) with the same thread and cache settings. It alternated the maximum between 12,000 and 2,400 ticks in ten pairs of launches. Each launch measured eight changes after two warmups. For each range the checksums of the visible map and the underlying 24 tiles matched across all 200 draws, including warmups. Checks exclude sidebar hover effects and run outside the timer. Both builds passed separate panning checks at 32 and 64 MiB.

Run `cargo test --release --locked --bin mca-selector change_activity_range -- --ignored --nocapture` with the panning fixture. For a comparison with the tag, copy the same test in `rust/src/preview_jump.rs` and the map crop helper in `rust/src/screenshot.rs` into a separate preview 18 checkout. These measurements compare Rust builds only.

## Terrain colors after preview 18

The renderer now chooses a color table for each chunk in a single pass. A [separate test](testing.md) checks mixed versions. To measure the cost on uniform terrain, all three CLIs exported the same 16,384 chunks to a 2,048 × 2,048 PNG. All 21 images, including warmups, had identical dimensions and decoded RGBA bytes. The input files stayed byte-identical.

| Windows x64 CLI | Median ms | Range ms | Median peak MiB |
|---|---:|---:|---:|
| Per-chunk colors | 579.27 | 570.58–590.46 | 26.56 |
| Rust before the change (`40ed7ed`) | 586.31 | 565.67–617.62 | 26.27 |
| Java 2.9 | 2,841.64 | 2,787.08–3,003.55 | 684.86 |

The current build ran 4.91× as fast as Java on this export. The two Rust timing ranges overlap and peak memory rose by about 0.3 MiB. Runs used the same Windows system described below, one processing worker, a warmup and all six launch orders. Timing includes startup and PNG encoding. The harness samples peak working set every 5 ms and checks pixels with FFmpeg outside the timer.

```powershell
& $rust -m fixture --terrain --side 4 -o sample
& $rust -m select -w sample -q 'Status = full' -o sample.csv
./scripts/benchmark.ps1 -Jar $jar -World sample -ImageSelection sample.csv -JavaFxModulePath $mods -Rust $rust -BaselineRust $previous -Threads 1 -Runs 6
```

### Scaled PNG exports

With `--blocks-per-pixel 16`, a 64 × 64 region fixture becomes a 2,048 × 2,048 overview. Each pixel represents one chunk. Switching scaled exports to the PNG Up filter and DEFLATE level 1 reduced file size without changing any decoded pixels.

| Input | [Previous encoder](https://github.com/vetoul/mca-selector-rust/commit/8e06401) | Current encoder |
|---|---:|---:|
| 4,194,304 chunks with repeating sand and grass | 11,406,281 bytes | 155,777 bytes |
| 16,384 chunks of varied terrain | 40,826 bytes | 20,882 bytes |
| Same terrain with an activity overlay | 43,405 bytes | 32,397 bytes |

The repeating pattern compresses unusually well. Ten alternating pairs on that fixture with four workers and a populated SQLite cache took a median **210.59 ms before and 181.16 ms after**. Median peak working set rose from 18.74 to 19.14 MiB. All 24 images including warmups matched the expected pattern. Source hashes matched after the runs. The smaller terrain and overlay comparisons also matched at 2, 4 and 8 blocks per pixel.

The default one-block export kept the original encoder. Repeating the full-detail test above with [8e06401](https://github.com/vetoul/mca-selector-rust/commit/8e06401) gave 560.19 ms and 19.90 MiB against 2,881.75 ms and 676.87 MiB for Java 2.9. All 21 decodes matched. The Rust build immediately before scaling took 558.25 ms.

## Combined filters after preview 18

On the 4,194,304-chunk fixture, `InhabitedTime < 1200 AND Status = full` built both columns in one scan in **2,030 ms**. The columns used 8,716,288 bytes together. The next ten searches took a median **5.39 ms** using the index and **2,666.23 ms** with fresh Rust scans. They included thresholds, single fields, negation, ranges and both AND and OR. Both paths used 12 workers, with alternating launch order and one initial pair excluded from the medians. The test verified every coordinate against the generator’s tick formula. It includes revision checks on the indexed path and excludes drawing and CSV output.

The [hidden Windows test](testing.md#desktop-workflows) starts with `InhabitedTime < 6000 AND Status = full`. Times include the background search and completed GPUI draw on an open map. Frame readback and monitor presentation are excluded.

| Generated chunks | Selected | First search | Median of ten edits |
|---:|---:|---:|---:|
| 147,456 with terrain | 73,718 | 50.53 ms | 1.18 ms |
| 4,194,304 single-state | 2,097,148 | 2,592.42 ms | 6.27 ms |

To repeat the engine comparison, set `MCA_SELECTOR_SCALE_FIXTURE` to the generated `--side 64` world and `RAYON_NUM_THREADS` to 12. Run `cargo test --release --locked --no-default-features --test filter_index time_combined_edits -- --ignored --nocapture`.

On the same 4,194,304-chunk world, the desktop coordinate index used **320 KiB** for `xPos` and `zPos` together, down from **8,512 KiB** in the [previous build](https://github.com/vetoul/mca-selector-rust/commit/b5f115f). Each region stores an axis origin only after verifying every present coordinate against its slot. Missing values remain absent. A mismatch keeps the stored values.

Four runs per build alternated which version went first. Each run checked 11 rectangles against every slot, alternating fresh scans and indexed searches with 12 workers. After the first rectangle built the index, the 40 remaining searches per build took a median **4.30 ms** with the new index and **6.08 ms** previously. This includes checking the world revision and excludes drawing. To repeat, substitute `time_coordinate_edits` for `time_combined_edits` above.

In a separate [desktop test](testing.md#desktop-workflows), `xPos >= -7 AND zPos < 6` selected 1,061,930 chunks on the open map. The first search including index creation and GPUI drawing took **2,251.43 ms**. Ten edits alternating between this rectangle and an empty result took a median **3.81 ms** through drawing. Frame readback and monitor presentation are excluded.

### Area filters after Preview 21

After a whole-dimension search for `InhabitedTime < 1200`, the development build can reuse those values when you add a rectangle or circle. In three runs on 4,194,304 generated chunks, building the index used 8,552,448 bytes and took a median 4.11 seconds. The initial unindexed scan ran first each time and took a median 2.04 seconds. A one-off area query never scans extra chunks to build an index.

| Follow-up searches | Pairs | Fresh Rust scan, median | Indexed, median | Indexed, slowest |
|---|---:|---:|---:|---:|
| Rectangle | 15 | 2,845.66 ms | 16.21 ms | 142.35 ms |
| Circle | 15 | 2,537.07 ms | 16.79 ms | 65.96 ms |

The test alternates which path runs first. It uses 12 workers with shapes centered at the origin and radii or half-widths of 128, 256, 512, 768 and 1,024 chunks. Fresh timings varied from 69.64 ms to 12.94 seconds across areas and runs. Indexed searches took less time in all 30 pairs. Each result matched the other path and the expected activity and position of every slot. Indexed times include world revision checks. Both measurements exclude drawing and CSV output.

To repeat, use the command above with `time_area_edits` in place of `time_combined_edits`.

### Fresh CLI scans

The Windows command-line builds ran `Status = full AND InhabitedTime < 1200` with one worker each. Each program read the same files and wrote a separate selection CSV. After a warmup, the six timed rounds used all launch orders. All 63 selections matched the other builds on their respective worlds, including warmups. Source file hashes were unchanged. The measured Rust executable had SHA-256 `12c041c20f5d3221ff249aed9c587912ad1f8bc312cd3e322f930fc59fcc6792`. Times include startup. Memory is the median peak working set.

| Sample | CSV rows | Rust ms | [Earlier Rust](https://github.com/vetoul/mca-selector-rust/commit/ad224db) ms | Java 2.9 ms | Rust MiB | Java MiB |
|---|---:|---:|---:|---:|---:|---:|
| 147,456 single-state chunks | 14,758 | 327.44 | 328.19 | 1,599.94 | 14.61 | 701.12 |
| 147,456 terrain chunks | 14,758 | 467.72 | 470.45 | 2,510.64 | 14.65 | 730.82 |
| [Six MCWorldLib regions](testing.md#imports-and-split-worlds) | 1,665 | 98.11 | 100.25 | 1,019.50 | 14.54 | 402.66 |

The two Rust builds had overlapping timings on every sample. One terrain run took 687 ms in the new build. The speedup from retaining columns applies to repeated desktop searches. To reproduce the CLI comparison, use the command below for each world. Generate the first two with `-m fixture --side 12`, adding `--terrain` for the second.

```powershell
./scripts/benchmark.ps1 -Jar $jar -World $world -Query 'Status = full AND InhabitedTime < 1200' -Rust $rust -BaselineRust $previous -Threads 1 -Runs 6
```

## Status filters after preview 18

On the 4,194,304-chunk fixture, the first indexed search took 2,242 ms. Changing the status filter then took a median **4.54 ms** with the desktop index and **2,674.91 ms** with a fresh Rust scan. Both paths used 12 workers and returned identical selections for all 15 queries, including exact names and a list of stages. Every generated chunk has status `minecraft:full`, so the index stored one constant per region in 163,840 bytes. Mixed regions need up to one extra byte per generated chunk.

The test alternates execution order for 14 pairs after a warmup pair. It checks each region’s mask and includes file revision checks on the indexed path. Times exclude drawing and CSV output. Use the `time_threshold_edits` command below with `time_status_edits` in its place.

A [hidden Windows test](testing.md#desktop-workflows) includes the background job and the completed GPUI draw. On the same 4,194,304 chunks, **Run filter** took 2,589 ms on first use and a median **6.11 ms** for ten edits. The map was already open at detail zoom. Timings exclude frame readback and monitor presentation. The test checked map pixels and selection counts after every edit, Undo and Redo.

The command line always scans the requested chunks. On a separate 147,456-chunk sample, `Status = full` took a median **317.85 ms** with the new reader, **314.94 ms** at `30eb20c` and **1,564.96 ms** with Java 2.9. Median peak working sets were 7.00, 7.01 and 697.20 MiB. The Rust timings overlap. Both were about 4.9 times as fast as Java on this sample. The two Rust builds used `--no-default-features`. All 21 sorted CSVs contained the same 144 complete regions. The test used one worker, a warmup and all six launch orders on the Windows system below.

```powershell
& $rust -m fixture --side 12 -o statuses
./scripts/benchmark.ps1 -Jar $jar -World statuses -Query 'Status = full' -Rust $rust -BaselineRust $previous -Threads 1 -Runs 6
```

The [extra status fixtures](testing.md#filters-and-versioned-data) each contain 32 chunks. Each chunk stores a 512 KiB list under the inactive lowercase key and a normal `Status` string. With 64-bit `LastUpdate`, the median was 52.12 ms and 8.56 MiB in Rust, 911.95 ms and 229.81 MiB in Java. With 32-bit `LastUpdate` it was 57.24 ms and 8.56 MiB in Rust, 905.60 ms and 229.83 MiB in Java. Each pair matched on 32 coordinates across all seven launches per program. These small tests stress skipping large lists. They use the launch order above with a development Rust build as the third program. To compare two programs, omit `-BaselineRust` and use `-World statuses-with-lists/long` or `-World statuses-with-lists/int`.

## Windows preview 17

The packaged Rust CLI and [MCA Selector 2.9](https://github.com/Querz/mcaselector/releases/tag/2.9) ran on the same Windows 11 Pro machine with a Core i9-14900K, 64 GiB RAM, an RTX 4090 and JDK 24. Each pair used the same generated data, one processing worker and four writers for file operations. Each row shows medians for five timed pairs after one warmup pair. The tools alternated launch order.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Select from 4,194,304 chunks | 17,437.82 | 64,630.35 | 3.71× | 14.99 | 941.18 |
| Select from 147,456 chunks | 339.85 | 1,598.43 | 4.70× | 13.02 | 702.46 |
| Find stone in 4,096 legacy chunks | 142.73 | 1,025.20 | 7.18× | 13.57 | 435.93 |
| Render a 2,048 × 2,048 surface PNG | 589.68 | 2,788.79 | 4.73× | 26.25 | 675.71 |
| Export 14,750 chunks | 101.81 | 756.08 | 7.43× | 12.46 | 231.89 |
| Set two fields in 16,384 shuffled chunks | 196.27 | 954.15 | 4.86× | 13.97 | 573.06 |

All 36 pairs agreed on the checked output. The activity filters returned 419,428 and 14,758 CSV rows. A separate stone filter selected four complete regions containing 4,096 copies of a pinned FastAnvil 1.12 chunk. The 4,194,304 RGBA pixels and all 16 exported files matched. The field edits preserved timestamps and matched the expected typed NBT in every chunk.

The timer runs from launch through process exit. Peak working set was sampled every 5 ms. Image pairs used fresh application caches. The OS file cache can affect large scans. Compare within each pair. These CLI measurements do not predict every save or GUI latency. See [reproduction commands](#reproduce-the-cli-benchmarks) for fixture generation.

In a separate [desktop zoom test](#zooming-during-a-scan) during an activity scan, all four center tiles reached full resolution in a median 12.64 ms on 4,194,304 single-state chunks and 22.23 ms on 2,166,784 terrain chunks. Each world had two warmups and seven timed jumps. See [the earlier build](benchmark-history.md#windows-preview-16) and [the first-search comparison](#first-search-after-preview-16) for context.

<details>
<summary>All five timed pairs and executable hashes</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Select from 4,194,304 chunks | 1 | 17,437.82 / 14.99 | 64,630.35 / 941.18 |
| Select from 4,194,304 chunks | 2 | 13,360.21 / 15.77 | 63,179.90 / 739.89 |
| Select from 4,194,304 chunks | 3 | 18,228.93 / 14.99 | 63,417.81 / 950.13 |
| Select from 4,194,304 chunks | 4 | 13,183.13 / 15.20 | 65,479.57 / 943.72 |
| Select from 4,194,304 chunks | 5 | 19,105.96 / 14.98 | 65,403.26 / 745.98 |
| Select from 147,456 chunks | 1 | 367.97 / 13.01 | 1,616.22 / 695.32 |
| Select from 147,456 chunks | 2 | 325.07 / 14.59 | 1,580.83 / 709.05 |
| Select from 147,456 chunks | 3 | 352.46 / 13.04 | 1,598.43 / 697.34 |
| Select from 147,456 chunks | 4 | 326.05 / 13.02 | 1,603.27 / 702.46 |
| Select from 147,456 chunks | 5 | 339.85 / 13.00 | 1,592.40 / 706.31 |
| Find stone in 4,096 legacy chunks | 1 | 142.73 / 13.52 | 980.05 / 433.73 |
| Find stone in 4,096 legacy chunks | 2 | 165.31 / 13.59 | 1,039.25 / 435.93 |
| Find stone in 4,096 legacy chunks | 3 | 139.16 / 13.55 | 1,023.55 / 436.81 |
| Find stone in 4,096 legacy chunks | 4 | 152.54 / 13.57 | 1,028.01 / 444.05 |
| Find stone in 4,096 legacy chunks | 5 | 138.21 / 13.57 | 1,025.20 / 434.79 |
| Render a 2,048 × 2,048 surface PNG | 1 | 604.96 / 26.23 | 2,788.79 / 675.71 |
| Render a 2,048 × 2,048 surface PNG | 2 | 569.16 / 26.27 | 2,754.76 / 677.95 |
| Render a 2,048 × 2,048 surface PNG | 3 | 578.45 / 26.17 | 2,804.68 / 673.70 |
| Render a 2,048 × 2,048 surface PNG | 4 | 601.82 / 26.25 | 2,772.71 / 679.99 |
| Render a 2,048 × 2,048 surface PNG | 5 | 589.68 / 26.26 | 2,831.04 / 674.09 |
| Export 14,750 chunks | 1 | 101.81 / 13.39 | 756.08 / 234.73 |
| Export 14,750 chunks | 2 | 98.87 / 12.13 | 764.71 / 239.66 |
| Export 14,750 chunks | 3 | 111.85 / 12.46 | 761.52 / 231.89 |
| Export 14,750 chunks | 4 | 104.21 / 12.37 | 749.46 / 224.21 |
| Export 14,750 chunks | 5 | 92.59 / 13.40 | 743.37 / 228.19 |
| Set two fields in 16,384 shuffled chunks | 1 | 205.43 / 13.97 | 1,019.57 / 574.49 |
| Set two fields in 16,384 shuffled chunks | 2 | 197.18 / 13.97 | 964.41 / 571.96 |
| Set two fields in 16,384 shuffled chunks | 3 | 182.56 / 13.96 | 930.33 / 573.48 |
| Set two fields in 16,384 shuffled chunks | 4 | 187.63 / 14.55 | 904.21 / 569.84 |
| Set two fields in 16,384 shuffled chunks | 5 | 196.27 / 13.95 | 954.15 / 573.06 |

- Windows CLI SHA-256 `d4537039e252d23aa2dcb829bc9bd911d7f321b3217a8eb06dd4893f6c8e3f53`
- Reference JAR SHA-256 `8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267`

</details>

### Whole-region reads on Windows

The first preview 17 candidate was slower on the 4,194,304-chunk activity filter. Across six timed pairs with each build first three times, the candidate took a median 23.18 s and preview 16 took 21.87 s. The 16 GiB input exceeds the free memory measured during this comparison. We then enabled the [Windows sequential-read hint](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew) for whole-region scans that visit the records in file order. The change leaves indexing and partial selections alone.

In a separate three-way check, each program ran first, second and last once. All nine CSVs matched byte for byte. The median was 19.44 s for preview 16, 19.48 s for the first candidate and 13.30 s with the hint. The three runs with the hint ranged from 12.95 to 13.37 s. The original slowdown varied with the run, and the file cache was not cleared. These measurements include launch and output.

On four smaller worlds, each candidate ran first six times in twelve timed pairs after one warmup pair. With the hint, the median for 147,456 chunks changed from 305.90 to 306.28 ms. The 16,384-chunk terrain filter changed from 79.75 to 79.73 ms. On the FastAnvil stone search the median rose from 121.17 to 123.46 ms. On MCWorldLib with `LastUpdate > 0` the median fell from 84.39 to 75.64 ms. Every output matched.

## Uniform block replacements after preview 17

A one-entry palette without stored indices, or with the classic all-zero index array, can be replaced in one step. Templates that create block entities still visit all coordinates. Nonzero arrays still go through index validation.

Filling air with glass across one generated 1,024-chunk region took **126.84 ms** with this change and **353.40 ms** [before the optimization](https://github.com/vetoul/mca-selector-rust/commit/176060c). Both Rust builds include the same handling of missing sections. Each chunk contains one section of stone and 23 sections of explicit or implicit air. The test verified all 24 palettes and heights, chunk positions, timestamps and original file bytes on every run.

The CLI-only release builds used one processing worker and four writers. The numbers include startup and writing a new copy. Each build ran first three times across six timed pairs after a warmup pair. The command also compares five save formats with Java 2.9 outside the timer.

```powershell
python scripts/validate_air.py $new $jar --baseline $old
```

## Workstation edits after preview 17

Filling 512 cauldrons across 4,096 generated chunks took **168.09 ms**, down from **238.85 ms** in [the previous build](https://github.com/vetoul/mca-selector-rust/commit/c319006). The editor now passes changed block positions directly to the point-of-interest writer for the same chunk. It no longer decompresses and scans the terrain twice. All 4,096 leatherworker records retained their positions and free-ticket counts.

The smaller comparison used a fresh 128-chunk copy and 16 fills per launch. Median times were 93.09 ms for Rust, 97.06 ms for the previous build and 3,766.45 ms for Java 2.9. Startup is included. The Windows benchmark samples peak working set every 5 ms. Samples ranged from 4.12 to 14.88 MiB for Rust and 1,610.78 to 1,785.03 MiB for Java. Polling can miss the peak on short runs. Java compiles a [regular expression inside its block loop](https://github.com/Querz/mcaselector/blob/88884a9/src/main/java/net/querz/mcaselector/version/java_1_18/ChunkFilter_21w43a.java#L148). This workload uses a literal block name. Its timing does not predict general editing speed.

Both comparisons used one processing worker, four writers, one warmup per program and six timed runs per program on the machine above. The larger test alternates launch order. The smaller test uses all six orders. Each chunk has 24 sections and one cauldron. Setup and checks run outside the timer. Java edits a disposable copy in place. Rust writes a new copy. The verifier checks every block, point of interest and timestamp, allowing different palette ordering and unused entries.

```powershell
python scripts/benchmark_sites.py compare $new $old
./scripts/benchmark.ps1 -ChangeFixture Sites -Rust $new -BaselineRust $old -Jar $jar
```

## Mixed entity and terrain filters after preview 17

On the [six-region sample](testing.md#imports-and-split-worlds), combining a block or biome filter with an entity filter now reads the requested terrain fields together. A separate entity record takes precedence even if it contains no mobs. Scripts and unusual data layouts still use the full decoder.

| Query | Matching chunks | Rust ms / MiB | Earlier Rust ms / MiB | Java 2.9 ms / MiB |
|---|---:|---:|---:|---:|
| `Palette contains "diamond_ore" AND #Entities > 0` | 100 | 136.77 / 14.57 | 200.91 / 16.66 | 1,066.20 / 400.18 |
| `Biome contains plains OR Entities contains pig` | 265 | 123.20 / 14.16 | 197.22 / 16.77 | 1,065.21 / 399.51 |
| `Palette contains stone AND #TileEntities > 0` | 81 | 113.89 / 14.55 | 197.17 / 16.37 | 1,067.90 / 396.33 |

The medians cover launch to exit and peak working set on the Windows machine above. After a warmup, each query ran in all six orders with one processing worker per program. Both Rust CLIs used the Windows package configuration. All 63 CSVs, including warmups, matched independently decoded coordinates. A fourth case with a missing proto-entity list differed from Java on these builds. The [test guide](testing.md#imports-and-split-worlds) covers the correction after Preview 22.

The new CLI had SHA-256 `8823b0cbfdf07b286c0b226649654675dca61cd350a486540f614012161e0041`. To repeat the comparison, build [4707771](https://github.com/vetoul/mca-selector-rust/commit/4707771) and the current CLI separately with `cargo build --locked --release`. Set `$old` and `$new` to their executable paths and use each query above.

```powershell
./scripts/benchmark.ps1 -World $world -Jar $jar -Rust $new -BaselineRust $old -Threads 1 -Runs 6 -Query 'Biome contains plains OR Entities contains pig'
```

## Smooth overlays after preview 17

The default CLI still uses the interpolation rules in Java 2.9. On the 2,048 × 2,048 surface image with an activity overlay from 0 to 12,000 ticks, the median Rust time was 624 ms with a peak working set of 20 MiB. Java took 3,002 ms and 690 MiB. All six pairs, including warmup, matched every pixel. To repeat this test, add `-ActivityOverlay` to the surface command in [the reproduction steps](#reproduce-the-cli-benchmarks).

The [boundary issue](https://github.com/Querz/mcaselector/issues/607) appears when adjacent regions have different values. The desktop now blends across those borders with **Smooth overlay** enabled. In a separate comparison of the headless Rust build, median CLI time increased from 602 ms with `--overlay-style smooth` to 629 ms with `--overlay-style continuous`. We used the same image, one worker and fresh application caches for each of eight alternating pairs after a warmup pair. All 178,307 changed pixels were within eight blocks of an internal region boundary. Alpha values were unchanged.

Run `cargo test --locked --release --test overlay_edges` to compare a four-region corner with the same arrangement inside a single region at five preview scales. The test also checks full and partial PNG exports, malformed neighbours and script scope.

## Opening a world after preview 17

The map index reads the 4 KiB sector locations and checks occupancy using a 2 KiB bitmap. This avoids allocating a timestamp table and a sorted slot list for each ordinary region. Large offsets, possible overlaps and incomplete final sectors go through the full header validator.

The table compares header reads inside one process. Both paths checked identical occupancy masks. The medians cover 16 timed pairs after a warmup pair, alternating launch order on the Windows machine above. For a generated fixture, set `MCA_BENCHMARK_ROOT` to the save directory and `RAYON_NUM_THREADS` to the worker count. Run `cargo test --release --locked --no-default-features --lib region::index::tests::time_occupancy -- --ignored --nocapture`.

| Input | Full header, 1 worker | Index, 1 worker | Full header, 12 workers | Index, 12 workers |
|---|---:|---:|---:|---:|
| 4,096 ordered regions | 136.60 ms | 121.59 ms | 19.60 ms | 18.63 ms |
| 2,116 terrain regions | 63.94 ms | 59.46 ms | 9.94 ms | 9.50 ms |
| 144 shuffled regions | 5.76 ms | 3.72 ms | 0.92 ms | 0.77 ms |

A separate launch-to-exit test used `-m scan` against [3b7d558](https://github.com/vetoul/mca-selector-rust/commit/3b7d558a37268eedb823806c12910ba4873398bf), with 20 timed pairs per input after one warmup. The 4,096-region median changed from 176.18 to 164.64 ms with one worker and 50.75 to 49.01 ms with twelve. The six-region MCWorldLib sample changed from 29.01 to 30.79 ms with one worker. Results varied across trials. An earlier run of the bitmap implementation measured a 1.7% slowdown on 4,096 regions with one worker and a 3.2% improvement on MCWorldLib. These small launch differences are inconclusive.

## Coordinate-only CSV searches after preview 18

On a generated world of 4,194,304 chunks, the 16-circle query below selected 27,216 positions across 64 regions. The CLI listed all 4,096 terrain files and read headers only for those 64 regions. This saved 4,032 file opens. The desktop still needs occupancy information for the entire map.

| Windows x64 CLI | Median elapsed | Median peak working set |
| --- | ---: | ---: |
| Selected headers | 62.83 ms | 6.87 MiB |
| [All headers](https://github.com/vetoul/mca-selector-rust/commit/179003e) | 184.28 ms | 8.69 MiB |
| Java 2.9 | 1,174.30 ms | 566.19 MiB |

Use the 16-circle command in the next section with the two release CLIs and the same Java jar. The test used one processing thread, warm caches and six timed runs per program covering every launch order. All 21 CSVs including warmups matched an independent check of the circle radii and chunk coordinates. A selection spanning the entire world still needs every terrain header.

## Position filters after preview 17

The current source evaluates circles, player filters and saved selections on 32 × 32 regions. Conditions that still need chunk data proceed to the usual scan. The baseline was [0d69343](https://github.com/vetoul/mca-selector-rust/commit/0d69343171091e2278f0fad368ecee2d635c8888), which already included the player fixes. Both Rust builds used `--release --locked --no-default-features`.

| Filter | Rust ms | Baseline ms | Java 2.9 ms | CSV rows |
|---|---:|---:|---:|---:|
| One circle | 216.74 | 259.34 | 1,162.36 | 15,112 |
| 16 circles | 193.54 | 375.62 | 1,154.12 | 27,216 |
| Two circles and activity | 202.81 | 276.35 | 777.85 | 203 |

Each row is a separate experiment on the same generated 4,194,304-chunk world and Windows system as preview 17. Each had one warmup and six timed runs per program, one for each launch order. The medians include startup, opening the world and writing the CSV. Compare builds within each row. The file cache was left intact. All 63 outputs matched their respective reference rows after sorting. Median peak working sets across the three tests ranged from 6.8 to 6.9 MiB for Rust, 8.2 to 8.5 MiB for the baseline and 249 to 562 MiB for Java.

To reproduce, use the [CLI benchmark setup](#reproduce-the-cli-benchmarks), set `$world` to the fixture generated with `--side 64` and `$baseline` to the earlier executable.

```powershell
$common = @{ Jar=$jar; Rust=$exe; BaselineRust=$baseline; World=$world; Threads=1; WriteThreads=4; Runs=6 }
./scripts/benchmark.ps1 @common -Query 'Circle contains "40;16;127"'
$centers = foreach ($x in -700,-250,250,700) {
    foreach ($z in -700,-250,250,700) { "$x;$z;23" }
}
./scripts/benchmark.ps1 @common -Query ('Circle contains "' + ($centers -join ',') + '"')
./scripts/benchmark.ps1 @common -Query 'Circle contains "-200;70;21,100;-12;9" AND InhabitedTime < 1200'
```

## Earlier comparisons

<details>
<summary>Thirteen workloads on a previous Rust build</summary>

The earlier series compared [`a4a49fd`](https://github.com/vetoul/mca-selector-rust/commit/a4a49fd) with Java 2.9. [Preview 13 results](benchmark-history.md#windows-preview-13) are also available.

In that run, all 78 pairs, including warmups, agreed on the checked outputs. For the largest selection each tool returned 419,428 rows from 4,194,304 generated chunks. The Rust median was 11.33 seconds with a peak working set of 16.16 MiB. Java took 33.39 seconds with 741.01 MiB.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 351.98 | 1606.09 | 4.56× | 12.96 | 701.99 |
| Surface PNG, 16,384 generated chunks | 707.81 | 2806.23 | 3.96× | 26.52 | 704.66 |
| Surface PNG, 225 full 1.19.4 chunks | 347.17 | 2571.09 | 7.41× | 20.69 | 311.79 |
| Chunk export, 14,758 selected chunks | 272.39 | 900.51 | 3.31× | 13.57 | 237.19 |
| Selection, 1,048,576 generated chunks | 2091.15 | 8845.85 | 4.23× | 13.36 | 1184.69 |
| Selection, 4,194,304 generated chunks | 11333.19 | 33385.61 | 2.95× | 16.16 | 741.01 |
| Selection, 147,456 shuffled chunks | 360.50 | 1710.46 | 4.74× | 12.98 | 703.73 |
| Surface PNG, 16,384 shuffled chunks | 708.36 | 3020.74 | 4.26× | 26.41 | 705.45 |
| Set timestamps, 16,384 shuffled chunks | 166.85 | 953.48 | 5.71× | 12.36 | 570.63 |
| Increment InhabitedTime by script, 16,384 shuffled chunks | 474.46 | 1534.63 | 3.23× | 16.02 | 436.43 |
| Smooth activity PNG, 16,384 generated chunks | 770.68 | 3022.20 | 3.92× | 26.59 | 689.21 |
| Surface PNG, rust-anvil r.11.-5 | 191.51 | 1675.58 | 8.75× | 21.03 | 338.96 |
| Surface PNG, rust-anvil r.8.-9 | 425.53 | 2910.50 | 6.84× | 22.98 | 463.82 |

### Method for the earlier series

- Windows 11 Pro, Core i9-14900K, 64 GiB RAM, RTX 4090, JDK 24. Each pair used the same machine, fixture, operation, one processing worker and four writers for file operations.
- Times cover startup through process exit. Each workload ran one warmup pair followed by five timed pairs, alternating launch order. The table reports medians. The harness samples peak working set every 5 ms. It excludes the operating system's shared filesystem cache.
- The default selection was `InhabitedTime < 1200`. The harness compares CSV rows, decoded image pixels or exported and edited records as appropriate. Image runs start with fresh application caches. Change runs use separate disposable copies of generated fixtures.
- OS cache state can affect large scans. Both programs ran the largest workload faster here than in the previous series. Compare the two programs within a run. These CLI results cannot predict interactive frame times or every modded world.

<details>
<summary>All timed pairs in milliseconds and MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 342.94 / 12.96 | 1628.73 / 697.38 |
| Selection | 2 | 351.98 / 12.96 | 1588.92 / 705.32 |
| Selection | 3 | 384.64 / 12.96 | 1579.93 / 701.99 |
| Selection | 4 | 352.55 / 12.96 | 1727.36 / 702.25 |
| Selection | 5 | 344.79 / 12.97 | 1606.09 / 695.46 |
| Generated PNG | 1 | 709.42 / 26.40 | 2803.21 / 710.79 |
| Generated PNG | 2 | 847.81 / 26.52 | 2849.81 / 670.84 |
| Generated PNG | 3 | 691.35 / 26.52 | 2846.23 / 705.65 |
| Generated PNG | 4 | 707.81 / 26.26 | 2806.23 / 704.66 |
| Generated PNG | 5 | 694.90 / 26.54 | 2773.99 / 682.50 |
| FastAnvil PNG | 1 | 356.51 / 20.66 | 2574.80 / 311.79 |
| FastAnvil PNG | 2 | 333.74 / 20.71 | 2513.76 / 296.79 |
| FastAnvil PNG | 3 | 347.17 / 20.63 | 2592.56 / 315.31 |
| FastAnvil PNG | 4 | 378.36 / 20.69 | 2425.35 / 290.19 |
| FastAnvil PNG | 5 | 329.79 / 21.91 | 2571.09 / 313.62 |
| Export | 1 | 272.39 / 13.55 | 897.36 / 232.97 |
| Export | 2 | 282.59 / 13.57 | 900.51 / 245.65 |
| Export | 3 | 250.36 / 13.54 | 888.54 / 237.19 |
| Export | 4 | 255.08 / 13.57 | 959.88 / 245.74 |
| Export | 5 | 274.04 / 13.58 | 1070.03 / 236.07 |
| Million-chunk selection | 1 | 2071.15 / 13.36 | 8816.29 / 1184.99 |
| Million-chunk selection | 2 | 2091.15 / 13.36 | 9021.51 / 1184.77 |
| Million-chunk selection | 3 | 2076.77 / 13.36 | 8928.42 / 1183.93 |
| Million-chunk selection | 4 | 2182.50 / 13.46 | 8845.85 / 1184.69 |
| Million-chunk selection | 5 | 2178.96 / 13.46 | 8698.35 / 940.36 |
| Four-million-chunk selection | 1 | 11397.95 / 16.17 | 33656.23 / 739.75 |
| Four-million-chunk selection | 2 | 11394.74 / 16.16 | 33385.61 / 739.52 |
| Four-million-chunk selection | 3 | 11333.19 / 15.31 | 34040.20 / 741.01 |
| Four-million-chunk selection | 4 | 10884.71 / 16.32 | 31819.23 / 747.89 |
| Four-million-chunk selection | 5 | 10760.91 / 15.77 | 32113.90 / 746.29 |
| Shuffled selection | 1 | 368.57 / 12.98 | 1694.10 / 695.91 |
| Shuffled selection | 2 | 354.43 / 14.43 | 1706.29 / 703.73 |
| Shuffled selection | 3 | 355.94 / 14.49 | 1710.46 / 703.75 |
| Shuffled selection | 4 | 360.50 / 12.98 | 1735.76 / 704.45 |
| Shuffled selection | 5 | 378.12 / 12.98 | 1734.16 / 702.29 |
| Shuffled PNG | 1 | 708.36 / 26.54 | 3035.67 / 707.27 |
| Shuffled PNG | 2 | 706.99 / 26.27 | 3099.74 / 707.78 |
| Shuffled PNG | 3 | 728.34 / 26.41 | 3020.74 / 683.23 |
| Shuffled PNG | 4 | 692.72 / 26.54 | 2938.36 / 692.08 |
| Shuffled PNG | 5 | 723.57 / 26.27 | 3011.08 / 705.45 |
| Timestamp | 1 | 166.85 / 12.36 | 1059.75 / 568.48 |
| Timestamp | 2 | 155.85 / 13.62 | 945.17 / 570.63 |
| Timestamp | 3 | 180.54 / 13.59 | 953.48 / 572.52 |
| Timestamp | 4 | 157.71 / 12.36 | 974.68 / 570.80 |
| Timestamp | 5 | 173.89 / 12.35 | 930.72 / 568.77 |
| Script | 1 | 474.46 / 15.99 | 1557.18 / 425.03 |
| Script | 2 | 463.56 / 16.02 | 1510.64 / 440.25 |
| Script | 3 | 476.46 / 16.02 | 1508.68 / 427.26 |
| Script | 4 | 569.63 / 16.07 | 1536.51 / 436.43 |
| Script | 5 | 467.02 / 16.02 | 1534.63 / 455.78 |
| Smooth activity PNG | 1 | 761.80 / 26.59 | 3245.67 / 706.61 |
| Smooth activity PNG | 2 | 770.68 / 26.45 | 2978.56 / 689.21 |
| Smooth activity PNG | 3 | 753.48 / 26.60 | 3092.15 / 684.30 |
| Smooth activity PNG | 4 | 773.78 / 26.65 | 3022.20 / 697.95 |
| Smooth activity PNG | 5 | 799.56 / 26.58 | 3003.67 / 686.38 |
| Unpadded PNG | 1 | 191.51 / 21.00 | 1675.58 / 337.12 |
| Unpadded PNG | 2 | 185.60 / 22.20 | 1669.35 / 332.99 |
| Unpadded PNG | 3 | 191.44 / 22.15 | 1693.66 / 364.15 |
| Unpadded PNG | 4 | 218.73 / 20.97 | 1741.46 / 344.02 |
| Unpadded PNG | 5 | 198.87 / 21.03 | 1655.57 / 338.96 |
| Modern PNG | 1 | 418.33 / 22.98 | 2900.86 / 462.18 |
| Modern PNG | 2 | 436.14 / 22.67 | 2843.96 / 469.26 |
| Modern PNG | 3 | 445.36 / 25.12 | 3011.68 / 463.82 |
| Modern PNG | 4 | 425.53 / 23.04 | 2910.50 / 467.71 |
| Modern PNG | 5 | 422.54 / 22.62 | 2990.09 / 418.50 |

</details>

</details>

## Large selection and field edits

A separate Windows run compared the packaged CLI from [`fcc5f8c`](https://github.com/vetoul/mca-selector-rust/commit/fcc5f8c90a40a8db487ce98c9b6e255ccb7f2375) with Java 2.9. Each test used one processing worker, four writers where applicable, one warmup pair and five timed pairs with alternating launch order. The table reports median elapsed times and median peak working sets. Both tools took longer on the large selection than in the earlier session above. Compare them within the same run.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Select from 4,194,304 generated chunks | 16,549.11 | 59,190.70 | 3.58× | 15.78 | 739.55 |
| Set two fields in 16,384 shuffled chunks | 201.17 | 963.04 | 4.79× | 14.04 | 573.91 |

Each selection yielded the same 419,428 CSV rows. All six edit pairs passed the timestamp and typed NBT checks. Use the [reproduction commands](#reproduce-the-cli-benchmarks) with `--side 64` for selection and `-ChangeFixture Counters -Side 4` for edits. The tested CLI had SHA-256 `0c222129fdef561ed394ff0b40a8584749a42debb5d1bdeca8abe4d7611cf968`.

### Timestamp edits and external chunks

Changing only timestamps preserves region layout, including gaps and padding. On 16,384 shuffled chunks [the layout-preserving build](https://github.com/vetoul/mca-selector-rust/commit/cbc7752) took 101.25 ms, compared with 100.42 ms for [the previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/6a003fa) and 951.66 ms for Java 2.9. All three agreed on the timestamp and typed NBT in every slot. Comparing each new Rust output directly with the input also confirmed that only timestamp bytes changed.

Checking the ownership of external chunks now opens each region once per directory scan. The following stress test uses one generated region with 1,024 external ZLIB records and two unrelated files. Most worlds have far fewer external chunks. Each run wrote a separate copy. Every output file and both unrelated files matched their expected bytes. The original remained unchanged.

| Operation | [Before](https://github.com/vetoul/mca-selector-rust/commit/171edb7) | [After](https://github.com/vetoul/mca-selector-rust/commit/6628702) |
|---|---:|---:|
| Delete all 1,024 chunks from the copy | 174.49 ms | 86.18 ms |
| Change all timestamps in the copy | 681.97 ms | 558.12 ms |

Both tests used the preview 15 PC, one worker, four writers and one warmup per program. The first reports medians over all six launch orders. The second uses eight timed pairs with alternating order. Run the commands with the corresponding CLI builds.

```powershell
./scripts/benchmark.ps1 -ChangeFixture Timestamp -Side 4 -Rust $layout -BaselineRust $previous -Jar $jar
python scripts/benchmark_external.py $before $after --runs 8
```

## Six-region map exports

These Windows runs compare the CLI (SHA-256 `dfc70330d7d3303e36d2cae31d06d1b1e4ca53d7e486f7bc4a7802ffa4baeb67`) with Java 2.9 on a temporary copy of the [MCWorldLib sample](testing.md#imports-and-split-worlds). Both tools exported the entire rectangle, including empty slots. Each pair matched all 1,572,864 RGBA pixels. The times and peak working sets are medians of five timed pairs after one warmup, alternating launch order with one processing worker and fresh caches.

| View | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Surface | 606.78 | 4148.91 | 6.84× | 24.84 | 620.53 |
| Layer at Y=61 | 206.12 | 1652.47 | 8.02× | 22.27 | 538.88 |
| Caves up to Y=96 | 377.92 | 2654.08 | 7.02× | 22.45 | 519.14 |
| Surface with opaque water | 586.61 | 3716.23 | 6.34× | 23.09 | 564.76 |

To reproduce, set `$world` to the copy and `$mods` to the JavaFX module path. Use the release binary and JAR from the [CLI setup](#reproduce-the-cli-benchmarks).

```powershell
$csv = "target/regions.csv"
"-2;-1","-2;0","-1;-1","-1;0","0;-1","0;0" | Set-Content -Encoding utf8 $csv
$opts = @{ Jar=$jar; Rust=$exe; World=$world; ImageSelection=$csv; JavaFxModulePath=$mods; Threads=1 }
./scripts/benchmark.ps1 @opts
./scripts/benchmark.ps1 @opts -ImageView Layer -RenderHeight 61
./scripts/benchmark.ps1 @opts -ImageView Caves -RenderHeight 96
./scripts/benchmark.ps1 @opts -ImageView Opaque
```

## Filtering by compression

On the preview 15 machine, the development CLI checked compression before decoding terrain. With 36,864 GZIP and 110,592 ZLIB chunks, the activity filter restricted to GZIP took 49% less time than [the previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/3443e6e39364cae0b96f5317f3332f77850184fc). The unrestricted activity filter took 1.1% longer. The median sampled peak working set across the four queries ranged from 13.16 to 13.77 MiB for the new CLI and 722.65 to 727.11 MiB for Java.

| Query | Matches | Previous Rust ms | New Rust ms | Java 2.9 ms | Java / new Rust |
|---|---:|---:|---:|---:|---:|
| Activity and GZIP | 3,691 | 497.46 | 252.36 | 2,530.58 | 10.03× |
| Activity and ZLIB | 11,067 | 494.87 | 420.05 | 2,522.98 | 6.01× |
| Activity only | 14,758 | 507.49 | 513.23 | 2,527.22 | 4.92× |
| GZIP only | 36,864 | 189.30 | 158.58 | 2,521.46 | 15.90× |

Each program ran once to warm up and six times with one worker, once in each possible launch order. Times are medians from launch to exit. All 84 CSVs matched the coordinates computed independently from the compression pattern and the fixture's activity rule `(193*x + 317*z) mod 12000 < 1200`.

<details>
<summary>Reproduce the mixed world and all four searches</summary>

Use fresh output paths and set `$rust`, `$previous` and `$jar` to the two CLI executables and the 2.9 JAR.

```powershell
& $previous -m fixture --side 12 --terrain -o target/uniform
python -c "for x in range(-192,192):
 for z in range(-192,192):
  if (x+z)%4==0: print(x//32,z//32,x,z,sep=';')" | Set-Content -Encoding ascii target/quarter.csv
& $previous -m change -w target/uniform -s target/quarter.csv --fields 'Compression=GZIP' -o target/mixed --process-threads 4
foreach ($query in 'InhabitedTime < 1200 AND Compression = GZIP',
                   'InhabitedTime < 1200 AND Compression = ZLIB',
                   'InhabitedTime < 1200', 'Compression = GZIP') {
    ./scripts/benchmark.ps1 -World target/mixed -Rust $rust -BaselineRust $previous -Jar $jar -Query $query
}
```

- Previous CLI SHA-256 `8e76bdedd86b3de1f6089429d08ccbd98c4be3b9c77636b6f1293dacb9a8275b`
- New CLI SHA-256 `bc68b5c8055f186d090ba95659fb0df17fa03deee3a4d1b8db2c43704588f636`

</details>

## Numeric palettes in 1.12 worlds

We checked [two searches](testing.md#filters-and-versioned-data) on the same 16,384 generated chunks after adding the slab and cauldron aliases. Both searches use names understood by all three builds. The 48-name query covers every color of wool, stained glass and concrete. All 42 searches returned the expected coordinates and the input files stayed unchanged.

| Search | Matches | Rust ms | Java 2.9 ms | Rust peak MiB | Java peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Exact palette of 48 names | 4,096 | 147.21 | 2,689.40 | 13.80 | 622.41 |
| Contains black concrete | 8,192 | 83.85 | 1,009.36 | 13.80 | 434.10 |

These Windows CLI medians include process startup. Each build used one worker and one writer. Java ran on JDK 24 with a 2 GiB heap limit. After one warmup, the benchmark ran all six orders of the three builds. The combined median was 231.06 ms for Rust and 232.11 ms for the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/ddf6debb55d118da03c933cc327255b674b04632). The difference between Rust builds was under 1%.

## Entity, biome and palette searches

These runs use the same [six-region sample](testing.md#imports-and-split-worlds), with 1,967 terrain chunks and 201 separate entity records. Both CLIs scanned the same copy using one worker. Each row gives the median of five timed pairs after one warmup pair, alternating launch order. All 24 pairs matched the selected CSV rows. The times include process startup. The Windows CLI had SHA-256 `135093db96b09532c998fc31e3e0599cc5ecff1df12fda0a82aa230dbacd71bf`.

| Query | Matches | Rust ms | Java 2.9 ms | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| `#Entities > 0` | 201 | 109.17 | 1,031.15 | 13.62 | 394.05 |
| `Entities contains pig` | 8 | 108.23 | 1,029.01 | 13.66 | 399.63 |
| `Biome contains plains` | 258 | 106.36 | 1,053.51 | 13.78 | 399.39 |
| `Palette contains "diamond_ore"` | 964 | 148.31 | 1,052.38 | 16.16 | 397.34 |

Run each query with the same `$world`, `$jar` and `$exe` as above. Use single quotes around the query in PowerShell to preserve the double quotes required by Java for block names with underscores.

```powershell
./scripts/benchmark.ps1 -World $world -Jar $jar -Rust $exe -Threads 1 -Query 'Palette contains "diamond_ore"'
```

### Reading palette names directly

The development CLI borrows identifiers from the decoded chunk whenever possible, skipping block properties for searches and counts. These runs compared it with [the previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/a7c95ac) and Java 2.9 on the Windows machine above. Each cell shows median elapsed milliseconds and median sampled peak working set in MiB. The programs used one processing worker, one warmup and six timed runs covering all six launch orders.

| Query | Matches | Previous Rust ms / MiB | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|---:|
| Diamond ore | 964 | 156.62 / 16.06 | 116.18 / 14.28 | 1,036.09 / 396.60 |
| Glow lichen | 2,912 | 415.90 / 17.29 | 290.31 / 14.61 | 1,623.68 / 655.14 |
| Lush caves | 1,664 | 263.68 / 13.54 | 243.75 / 13.30 | 1,620.14 / 655.31 |
| Glow lichen and lush caves | 752 | 414.58 / 17.42 | 299.23 / 14.60 | 1,625.09 / 654.68 |

The diamond ore search used the 1,967-chunk sample above. The other three used 16 copies of the [FastAnvil 1.19.4 region](testing.md#terrain-and-overlays), with chunk positions updated. This gives 10,816 records including incomplete terrain. All 84 CSVs matched the coordinates calculated from the palettes using nbtlib. The Rust CLI SHA-256 was `b9ac340344acb377419e4b079025b655fcecfe1c7c5beeb428bc13ea2758d451`.

Use Python with nbtlib and NumPy. The generated world is for read benchmarks only. Other embedded coordinates still refer to the original sample.

```powershell
python scripts/palette_fixture.py 1.19.4.mca --output target/palettes
$common = @{Jar=$jar; Rust=$exe; BaselineRust=$previous; Threads=1; Runs=6}
./scripts/benchmark.ps1 @common -World $world -Query 'Palette contains "diamond_ore"'
./scripts/benchmark.ps1 @common -World target/palettes -Query 'Palette contains "glow_lichen"'
./scripts/benchmark.ps1 @common -World target/palettes -Query 'Biome contains "lush_caves"'
./scripts/benchmark.ps1 @common -World target/palettes -Query 'Palette contains "glow_lichen" AND Biome contains "lush_caves"'
```

Add `--diamond-benchmark DIR0` to the [MCWorldLib validation command](testing.md#imports-and-split-worlds) with the first output directory. Pass the last three output directories to `python scripts/palette_fixture.py 1.19.4.mca --lichen DIR1 --caves DIR2 --both DIR3` to verify every CSV in those runs.

### Searching numeric biome arrays

For a single biome, the filter can search a validated numeric array directly. On 1,845 arrays from the [MCWorldLib sample](testing.md#imports-and-split-worlds), searching for `lukewarm_ocean` took **0.096 ms** in memory, down from **1.895 ms** to build and search sets. The benchmark compares every result for membership, equality, a second biome and an absent biome. It alternates order for 30 timed pairs per case after one warmup pair. These times exclude reading and decoding chunks.

Across 18 launches per program with one worker, the full command took a median **104.02 ms** in Rust, **103.33 ms** [before the change](https://github.com/vetoul/mca-selector-rust/commit/3aba70c) and **1,035.93 ms** in Java 2.9. There was no consistent end-to-end improvement over the prior Rust build. All 57 CSVs including warmups matched the 603 coordinates independently decoded with NumPy and nbtlib.

```powershell
$env:MCA_SELECTOR_ENTITY_FIXTURE = $world
cargo test --release --locked --no-default-features --lib measure_numeric_biome_searches -- --ignored --nocapture
./scripts/benchmark.ps1 -World $world -Rust $exe -BaselineRust $previous -Jar $jar -Threads 1 -Runs 18 -Query 'Biome contains "lukewarm_ocean"'
```

### Searching for multiple biomes

For numeric grids, each query resolves aliases once. IDs 0–255 fit in four 64-bit words. Modded integer IDs outside that range use a separate set. Repeated rows contribute no new IDs. The in-memory test above also compares four multi-name filters on 1,845 decoded arrays. They took 0.31–0.36 ms each, down from 1.88–1.97 ms using a hash set per chunk.

Median full command times for `Biome intersects "lukewarm_ocean,mountains"` with one processing thread on Windows 11, i9-14900K and JDK 24.0.2. After a warmup, the six timed rounds used every ordering of the three programs.

| Input | [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/156f104) | Rust | Java 2.9 | Selected |
| --- | ---: | ---: | ---: | ---: |
| MCWorldLib, 1,967 chunks | 105.8 ms | 102.6 ms | 1,046.1 ms | 805 chunks |
| Generated, 65,536 chunks | 444.1 ms | 245.8 ms | 1,888.0 ms | 48 regions |

The MCWorldLib timings overlap between Rust builds. The generated fixture isolates numeric grids with repeated layers and no terrain. Its 45% reduction in command time is specific to this workload. All 42 CSVs including warmups agreed with independent checks of the sample NBT or the generated pattern. Input file hashes stayed unchanged.

```powershell
python scripts/biome_fixture.py BiomeTest
foreach ($inputWorld in $world, 'BiomeTest') {
    ./scripts/benchmark.ps1 -World $inputWorld -Rust $exe -BaselineRust $previous -Jar $jar -Threads 1 -Runs 6 -Query 'Biome intersects "lukewarm_ocean,mountains"'
}
```

### Checking every packed block index

A `#Blocks` count now checks every stored index even when all or none of a section’s block types match the filter. For common layouts the counter checks several indices per word. Uniform sections without packed data still return immediately.

On the same 1,967-chunk MCWorldLib sample, the following medians include startup and output with one worker. Each row used one warmup pair and 12 timed pairs, alternating launch order. NumPy and nbtlib independently decoded the indices. All 52 pairs matched those totals. The absent-block control took 1.39 ms longer with the added validation.

| Block | Count | [Before](https://github.com/vetoul/mca-selector-rust/commit/16ad646) | Checked |
|---|---:|---:|---:|
| Stone | 17,622,689 | 144.10 ms | 107.49 ms |
| Diamond ore | 3,669 | 114.02 ms | 105.59 ms |
| Air | 89,749,093 | 133.57 ms | 111.82 ms |
| Barrier | 0 | 104.52 ms | 105.91 ms |

Run `python scripts/benchmark_counts.py PREVIOUS_CLI CHECKED_CLI PATH_TO_MCWORLDLIB_SAMPLE` with Python 3.11 or later. The script verifies the pinned files, benchmarks a temporary copy and checks its bytes again. The baseline is the Rust executable used for the palette searches above. The checked CLI SHA-256 was `bbd8f222c0243bee63948067ecd4771a540a721194a95717b0105905dec9890c`.

## Import safety and speed

### Zero-offset imports after Preview 18

When a layer has no free sectors and all its stored chunks are selected, Rust can stream it in disk order. A partial selection, a surviving destination chunk or a required change to a mob link still goes through the record editor. Empty slots lose any stale timestamps.

| Generated terrain | Current source ms / MiB | Preview 18 ms / MiB | Java 2.9 ms / MiB |
|---|---:|---:|---:|
| 8,192 shuffled chunks | 69.08 / 15.35 | 86.69 / 15.53 | 970.70 / 565.16 |
| 16,384 sequential chunks | 86.57 / 15.35 | 83.40 / 15.42 | 1,229.08 / 606.17 |

The Windows CLIs ran all six launch orders after a warmup, with four processing workers, two writers and a fresh destination containing one empty region. The table gives median launch-to-exit time and median peak working set. The verifier reads the Windows process counters after exit and starts the JDK 24 JVM directly. It checked region names, occupied slots, timestamps and NBT for all 42 outputs. The Rust candidate used the Windows package configuration and had SHA-256 `bf78e32875b3af4f394f9ab6de8d66ef6a60cd988546bd617230404330f2689c`.

The sequential result varied. One candidate run took 674 ms. In 36 further alternating pairs, the candidate took 81.25 ms and Preview 18 took 83.91 ms. The ranges overlap. To repeat the three-way runs, add `--baseline PATH_TO_PREVIEW_18_CLI` to the [import command](#reproduce-the-cli-benchmarks). Add `--sparse` for the shuffled case.

On the [MCWorldLib sample](testing.md#imports-and-split-worlds), add `--import-baseline PATH_TO_PREVIEW_18_CLI` to the validation command. A single processing worker and one writer copied the six regions in 107.68 ms, down from 116.67 ms. The medians cover 12 alternating pairs after a warmup pair. All 26 outputs retained the compressed data for 1,967 terrain chunks and had fresh IDs for all 395 mobs across 201 entity records.

### Earlier full-region imports

A separate zero-offset import used 16,384 generated terrain chunks, four processing workers, two writers and a fresh destination containing one empty region file outside the import area. Java 2.9 skips destinations with no region files. Six timed runs per build followed a warmup. Each trial checked region names, slots, timestamps and decoded NBT, reusing verified file hashes when outputs matched exactly.

| Build | Median ms |
|---|---:|
| Preview 13 | 71.00 |
| Rust with entity ID checks | 87.29 |
| Java 2.9 | 1,313.00 |

The extra ID scan costs time on this fixture, which has no live entities. It prevents a paste from a cloned save from reusing IDs. Separate tests verify passenger and leash references. A Rust-only comparison kept the ID scan enabled and measured the effect of streaming fully allocated region files.

| Physical sector order | Before streaming | With streaming |
|---|---:|---:|
| Sequential | 87.96 ms | 87.58 ms |
| Shuffled | 157.93 ms | 81.60 ms |

These are medians of 14 alternating pairs after a warmup, comparing [`5f50268`](https://github.com/vetoul/mca-selector-rust/commit/5f50268) with [`a4a49fd`](https://github.com/vetoul/mca-selector-rust/commit/a4a49fd). The sequential ranges overlap. Those builds required every slot to be occupied for streaming.

### Vertical imports

On 4,096 generated chunks, copying section 3 down to section 2 took a median **110.48 ms in the packaged Rust CLI and 1,143.29 ms in Java 2.9**. Both CLIs used four processing workers, two writers and fresh identical copies. The six timed runs followed a warmup and reversed launch order each round. Timings include application startup and writing the result. Fixture creation and verification are separate.

Every output retained section 3, added the expected section 2 and matched the chunk timestamps, slots, block states, biomes and remaining fields. The check accepts Java’s extra empty tick and block entity lists and differences in section ordering. A second test shifts upward. This fixture stores only one terrain section per chunk. Rust copied all 4,096 sections up to section 4, while Java 2.9 kept only the original sections. The upward case is excluded from the timing comparison.

After adding build-height checks, the same downward test took a median 230 ms in Rust, 178 ms in the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/c9f5ebe32d51cb4bbeddbf47bbed0a01739c815c) and 3,196 ms in Java 2.9. All 21 outputs, including warmups, passed verification. Each round reversed the order of the three programs. The upward check again copied all 4,096 sections in both Rust builds and zero in Java.

Timings varied on this shared PC. In a second comparison restricted to the same eight logical processors, each Rust build was faster in eight of 16 alternating pairs after two warmup pairs. The medians were 280 ms with checks and 274 ms without. The median of the paired time ratios was 1.003. This fixture has one stored section per chunk and no saved upper limit. The [custom-height test](testing.md) measures correctness separately.

Run `python scripts/benchmark_sections.py PATH_TO_CLI PATH_TO_MCA_SELECTOR_2.9.jar` with nbtlib and NumPy. To include an earlier Rust build in the same trials, add `--baseline PATH_TO_PREVIOUS_CLI`.

## Desktop tile generation

The Windows build using [conic-worldmap 6e38b46](https://github.com/vetoul/conic-worldmap/commit/6e38b462244235a5334f3d21ae7617aaa86d646c) rendered every pixel identically to Java 2.9 in 70 paired trials. Both renderers read the same temporary region file. The island fixture has 1,024 generated chunks. The [FastAnvil fixture](testing.md#terrain-and-overlays) has 676 chunks from 1.19.4, including incomplete terrain.

| Blocks per pixel | Island Rust ms | Island Java ms | FastAnvil Rust ms | FastAnvil Java ms |
|---:|---:|---:|---:|---:|
| 1 | 26.92 | 64.00 | 120.63 | 1589.61 |
| 2 | 11.65 | 22.48 | 74.67 | 457.83 |
| 4 | 7.58 | 13.19 | 65.43 | 179.79 |
| 8 | 6.59 | 11.02 | 61.45 | 102.55 |
| 16 | 6.19 | 10.17 | 61.33 | 88.95 |

Each cell is the median of five timings after two warmups per zoom level, alternating order. Each side rereads and decodes the region with a warm process and shared OS cache. Rust runs the preview path with an empty tile cache, including compression and SQLite insertion. Java loads the region and calls `TileImage.generateImage`, ending before disk caching. Pixel comparison, process startup, GPU upload and frame presentation are outside the timers. These measurements apply to terrain generation. The desktop can also show header-only coverage at distant zoom levels.

To reproduce on Windows with JDK 24, set `$mods` to the semicolon-separated absolute paths of the JavaFX 21 Windows module JARs, including controls and swing. Omit the final two lines to test only the generated island.

```powershell
$env:MCA_SELECTOR_REFERENCE_JAR = (Resolve-Path "path/to/mcaselector-2.9.jar").Path
$env:MCA_SELECTOR_JAVAFX_PATH = $mods
$env:MCA_SELECTOR_TILE_REGION = $null
cargo test --release --locked --test preview -- --ignored --test-threads=1 --nocapture
$env:MCA_SELECTOR_TILE_REGION = (Resolve-Path "path/to/1.19.4.mca").Path
cargo test --release --locked --test preview -- --ignored --test-threads=1 --nocapture
```

### Changing height with prepared terrain

The same commands run `compare_height_switches`. Each renderer draws the same four 512 × 512 views in sequence. Rust and Java 2.9 both retain one region, using [prepared terrain](https://github.com/vetoul/conic-worldmap/commit/919e5ff820709a32507d44aea5fbcdaecfabf6c6) and `minimizeForRendering` respectively. A second Rust session rereads the region each time. Each redraw starts without a finished tile. The order rotates across all three paths. All 96 sets of RGBA buffers matched, including warmups.

| View | Island Rust ms | Island reread ms | Island Java ms | FastAnvil Rust ms | FastAnvil reread ms | FastAnvil Java ms |
|---|---:|---:|---:|---:|---:|---:|
| Below 319 | 12.64 | 22.34 | 91.50 | 16.83 | 57.97 | 1,740.93 |
| Layer 52 | 6.33 | 14.90 | 14.22 | 5.81 | 46.40 | 13.27 |
| Caves 63 | 28.55 | 38.34 | 156.65 | 49.57 | 90.62 | 753.60 |
| Below 56 | 11.82 | 19.74 | 42.43 | 14.00 | 54.30 | 421.32 |

Each cell is the median of nine redraws after three warmups on Windows. Rust includes compression and SQLite insertion. Java stops timing after image generation. Both exclude GPU presentation, file copying and pixel comparison. Actual viewport latency also depends on how many regions fit in the [file and memory limits](desktop.md).

The Windows [GPU test](testing.md#run-the-optional-windows-tests) (`--only redraw_height_views`) measures four consecutive changes through the completed GPUI draw in a hidden 1,280 × 820 window. Four workers draw four visible regions of the generated island world. Each pass starts with an untimed view and clears finished tiles before each change. The table shows ten timed sequences per setting, two per process in reverse order on the second pass. Of 150 frames, 25 supplied the reference with reuse disabled. The other 125 matched their reference.

| Max files | Median for four changes | Range | Prepared terrain |
|---:|---:|---:|---:|
| 0 | 199 ms | 189–224 ms | 0 MiB |
| 1 (default) | 166 ms | 162–176 ms | 4.1 MiB |
| 4 | 125 ms | 120–140 ms | 16.6 MiB |

These Windows timings include task scheduling and drawing. They vary with system load. Memory figures cover terrain reservations, excluding GPU textures, temporary buffers and allocator overhead.

## Panning back over recently viewed terrain

The development build reserves space for each visible region once and discards the most distant tiles first. This test compares it with the [previous cache](https://github.com/vetoul/mca-selector-rust/commit/c2541d99af1f38bd258525c6c924c91460e3c36c) on the same renderer. It measures one route through 13 views in a hidden 1,280 × 820 GPUI window. Each step moves by one region at six logical pixels per chunk. The route covers 48 distinct tiles, 24 visible at a time.

| Cache | Cold median | Warm median | Warm p95 | Warm misses per trip | Peak tile pixels |
|---|---:|---:|---:|---:|---:|
| Previous, 64 MiB | 756.03 ms | 86.20 ms | 118.78 ms | 40 | 40 MiB |
| Revised, 32 MiB | 748.07 ms | 74.21 ms | 102.80 ms | 32 | 32 MiB |
| Revised, 64 MiB | 722.49 ms | 5.11 ms | 5.58 ms | 0 | 48 MiB |

All six launch orders ran once with 12 Rayon threads and an empty SQLite cache per launch. Each launch measured the first trip and seven repeats. Each warm median covers 42 trips. The p95 is the 40th fastest. Times sum the waits from camera changes to completed draws, excluding frame readback and monitor presentation. The frame checksums at all 13 stops matched on all 144 trips. Tile memory measures retained RGBA pixels only. This test compares Rust builds and excludes Java.

Use a fresh PowerShell session with a new fixture and cache directory. Set `MCA_SELECTOR_TILE_MIB` to 32, 64, 128 or 256 before running the test. The previous cache always uses 64 MiB.

```powershell
cargo run --release --locked -- -m fixture --side 12 --terrain -o target/pan-world
$env:MCA_SELECTOR_BENCH_WORLD = (Resolve-Path target/pan-world).Path
$env:MCA_SELECTOR_TILE_MIB = '64'
$env:RAYON_NUM_THREADS = '12'
$env:LOCALAPPDATA = (New-Item -ItemType Directory -Path "target/pan-$([guid]::NewGuid())").FullName
cargo test --release --locked --bin mca-selector pan_back_and_forth -- --ignored --nocapture
```

### Java 2.9 and GPUI on the same route

On Windows with an i9-14900K and RTX 4090, the first 13-stop trip took **1.13 s in [Rust](https://github.com/vetoul/mca-selector-rust/commit/df6631a2c5055c3ede3a88db0b322045b29a4fa5)** and **8.50 s in Java 2.9**. The test uses the generated 147,456-chunk terrain fixture above. It measures the sum of waits for the map to finish drawing at each stop, excluding frame readback and monitor presentation.

| Implementation | First trip | Repeat trip | Repeat p95 | Peak working set |
|---|---:|---:|---:|---:|
| [Previous Rust](https://github.com/vetoul/mca-selector-rust/commit/abd0db7f05c6bb6249bd11b78a6c1604e85c0a5b) | 1,149 ms | 11.67 ms | 17.23 ms | 211 MiB |
| Rust | 1,133 ms | 11.15 ms | 15.22 ms | 208 MiB |
| Java 2.9 | 8,503 ms | 667.61 ms | 753.70 ms | 657 MiB |

Each application used 12 processing threads and a fresh cache per launch. All six launch orders ran once. Medians cover six first trips, 42 repeat trips and six process peaks per implementation. The two Rust builds had overlapping times. The slowest first trips took 2.28 s in the current build, 2.74 s in the previous build and 11.82 s in Java.

Both tests use hidden views at six logical pixels per chunk. The [Java harness](https://github.com/vetoul/mca-selector-rust/blob/main/scripts/PanOracle.java) drives the original JavaFX map canvas, including its update and draw timers. The [Rust test](https://github.com/vetoul/mca-selector-rust/blob/df6631a2c5055c3ede3a88db0b322045b29a4fa5/rust/src/preview_jump.rs) drives the editor through GPUI and waits for tile notifications. At this scale the applications choose different sampling levels. Java draws 256 × 256 terrain tiles and Rust draws 512 × 512 tiles. The test checks frame consistency within each application and across Rust builds. Two Java draws needed a retry after the tile state indicated readiness. See the separate tile test above for cross-renderer pixel comparisons at matching resolutions.

Use the generated world above, Python 3.11 or later with nbtlib and NumPy, and the same JDK, JavaFX module path and trusted Java 2.9 JAR as the tile test. Optionally add `--baseline` with the previous Rust test executable. Choose an unused CSV name.

```powershell
$tests = cargo test --release --locked --bin mca-selector --no-run --message-format=json |
    ConvertFrom-Json | Where-Object { $_.profile.test -and $_.executable }
python scripts/benchmark_pan.py target/pan-world $tests.executable $jar --javafx $mods --csv target/panning.csv --stops-csv target/stops.csv
```

The optional `--stops-csv` records all 13 stops on the first trip in microseconds. Stop 0 measures the wait for the first complete view of 24 regions. Stops 1–6 each reveal four new regions. The last six return over the same terrain. The harness checks the sum against the trip total, allowing for rounding. The timings exclude process startup and frame readback.

### Time to the first complete view

The full-detail map can now use eight readers when the processing pool has at least 16 threads and the tile budget is at least 64 MiB. A 32 MiB budget, an active overlay or a smaller pool keeps the previous limit. The idle connection pool still holds at most four readers per view.

On Windows, the same 13 stops over 147,456 generated chunks gave these medians. The comparison ran all six launch orders with a fresh application cache each time. It used 16 processing threads per application, four Java writers and a 64 MiB Rust tile budget.

| Version | First complete view | First trip | Repeat trip | Repeat p95 | Peak working set |
| --- | ---: | ---: | ---: | ---: | ---: |
| Java 2.9 | 1,390 ms | 2,463 ms | 706.86 ms | 802.62 ms | 727 MiB |
| [Rust with four readers](https://github.com/vetoul/mca-selector-rust/commit/81fab0eccbaca8b36c186e570585d8d94088c75f) | 225 ms | 547 ms | 9.74 ms | 14.44 ms | 213 MiB |
| Rust with eight readers | 180 ms | 485 ms | 9.13 ms | 11.77 ms | 224 MiB |

The first complete view took 20% less time with eight readers. The first trip was faster in five of six rounds. The median process peak grew by 11 MiB. Both Rust versions produced the same frames and reused all visible tiles on repeat trips. Java and Rust use different sampling levels, as described above.

With a 32 MiB budget, both builds kept the four-reader limit and had to reload offscreen tiles. Across three comparisons with 126 repeat trips per build, the median rose from 32.55 to 33.94 ms, while p95 fell from 43.04 to 42.38 ms. In a separate run with CPU affinity restricted to the same 16 logical processors, the medians were 34.73 and 35.08 ms. The new build had a slower tail in that run (79.56 ms p95 versus 46.73 ms).

To repeat this comparison, add `--threads 16 --baseline PATH_TO_PREVIOUS_TEST_EXE` to the panning command above. The default is 12 threads. The baseline must be a separate copy of the earlier desktop test executable with per-stop timing enabled.

### Reusing SQLite connections while panning

Each worker has exclusive use of a SQLite connection while it reads or renders a batch. The current overview holds up to four idle connections. [Full detail](#returning-to-full-detail) has its own four, which survive zoom changes. A world reload, display change or cache clear discards them. Final connections close on background workers to keep database checkpoints off the UI thread.

On the same 13-stop route with a **32 MiB** texture budget, 32 tiles needed reloading on each repeat trip. Reusing connections reduced median repeat time from **167.80 ms to 35.85 ms**. At **64 MiB**, all 48 tiles stayed in memory and repeat times were similar.

| Texture budget | First trip before / after | Repeat before / after | Repeat p95 before / after | Process peak before / after |
|---|---:|---:|---:|---:|
| 32 MiB | 1,161 / 973 ms | 167.80 / 35.85 ms | 202.94 / 55.46 ms | 195.38 / 196.34 MiB |
| 64 MiB | 1,117 / 983 ms | 11.12 / 10.96 ms | 15.84 / 12.28 ms | 211.83 / 212.03 MiB |

These figures compare the [previous Rust build](https://github.com/vetoul/mca-selector-rust/commit/df6631a2c5055c3ede3a88db0b322045b29a4fa5) with connection reuse. Each row covers six alternating pairs with 12 workers and separate application caches. Medians use all first trips, 42 repeats per build and six process peaks per build. The visible map matched at all 13 stops across both builds and budgets. Input hashes matched after the runs. A second six-pair run at 32 MiB gave repeat medians of 137.63 ms before and 35.13 ms after.

Zooming during an activity scan gave mixed results. In a follow-up with 20 pairs on the 4,194,304-chunk world, first zooms took a median 91.62 ms before and 89.19 ms after. Across 140 repeats per build, median latency rose from 25.58 to 28.51 ms while p95 fell from 51.72 to 47.11 ms. Each zoom waited for all four detail tiles after cancelling the previous view.

Use the test executables above. Run separately for each budget and use a new output path each time.

```powershell
python scripts/benchmark_pan.py target/pan-world $tests.executable --baseline $previousTest --tile-mib 32 --csv target/pan32.csv
```

## First activity tile on a large map

The map now requests one region per worker before switching to 16 at a time on activity overviews above 2,048 regions. This changes when the first center tiles appear. The rest of the map still renders in batches.

| Time from fitting the world and enabling Activity | Previous Rust | Updated Rust |
| --- | ---: | ---: |
| First draw with a terrain tile | 100.0 ms | 21.8 ms |
| All 2,116 regions drawn | 4.261 s | 4.297 s |

The first tile appeared sooner in the updated build in all six pairs. Full completion took about 0.8% longer at the median. The two builds alternated launch order after one warm-up each on a Windows PC in use. Each launch used a fresh application profile, six Rayon threads and the same generated 46 × 46 terrain world with 2,166,784 chunks. The Windows file cache stayed warm. The hidden GPUI window drew at 1,280 × 820. Timing excludes indexing, monitor presentation and the final image readback. Every run produced the same map checksum and left input hashes and timestamps unchanged.

To reproduce this measurement, use the terrain fixture and commands below with `RAYON_NUM_THREADS` set to `6` and replace `zoom_during_activity` with `fit_activity_overview`. For the baseline, run the same test with [the earlier scheduler](https://github.com/vetoul/mca-selector-rust/blob/1286b7ae12b72740198c0e21568815d7ca727e51/rust/src/preview.rs).

## Zooming during a scan

A hidden GPUI window fits the generated world and turns on Activity. The earlier tests below issued 48 initial tile requests. Current builds start with three when at least three workers are available. After a 20 ms timer it resets zoom to 100%. Timing starts with the zoom command and ends when a draw has all four center tiles at full resolution with no pending work. It includes map rendering and scheduling. It excludes monitor presentation and Java.

### Returning to full detail

The desktop editor now keeps four SQLite readers available for full detail while the overview renders. All 14 pairs of launches on each world had faster median repeat zooms than [the preceding version](https://github.com/vetoul/mca-selector-rust/commit/d12dfdf4c13794ef2eaa79ccafd09cf61747fd8f). First zooms took slightly longer in this sample and process peaks rose by 5–6 MiB.

| World | First zoom before / after | Repeat before / after | Repeat p95 before / after | Peak before / after |
|---|---:|---:|---:|---:|
| 4,194,304 single-state chunks | 65.8 / 69.6 ms | 26.54 / 5.36 ms | 35.37 / 17.88 ms | 116 / 122 MiB |
| 2,166,784 terrain chunks | 114.8 / 121.8 ms | 27.83 / 6.45 ms | 32.71 / 17.73 ms | 115 / 120 MiB |

Each launch used a fresh profile, 12 workers and a 64 MiB tile budget. Each build went first seven times per world. The tables use medians and the nearest-rank p95 across 98 repeats per build and world, excluding the first two of nine zooms per launch. Peaks are median Windows working sets. The slowest first zoom took 245 ms in the new build.

The 13-stop panning route showed a small slowdown. Across six launches per build at 32 MiB, the median repeat went from 36.10 to 36.26 ms and p95 went from 50.46 to 55.95 ms. At 64 MiB, the median went from 10.76 to 10.93 ms and p95 from 12.04 to 12.73 ms.

For a longer test, replace `zoom_during_activity` in the command below with `zoom_and_verify_activity_frames`. It renders each result to an image after timing, checks the map checksum and verifies that the previous images were released. Three runs per world matched across all 384 frames. Input hashes stayed unchanged.

### Earlier results

On preview 15, a run with two warmups and seven timed jumps per world reached all four detail tiles in a median 20.27 ms on 4,194,304 single-state chunks and 22.25 ms on 2,166,784 terrain chunks. A separate comparison of two earlier scheduler builds follows.

| Generated world | Earlier median | Revised median | Earlier p95 | Revised p95 |
|---|---:|---:|---:|---:|
| 4,194,304 single-state chunks | 22.36 ms | 19.71 ms | 36.69 ms | 36.33 ms |
| 2,166,784 terrain chunks | 38.34 ms | 20.98 ms | 53.29 ms | 37.77 ms |

The two scheduler builds ran the same GPUI test on Windows with 12 Rayon threads. The earlier scheduler finished every assigned region. The revised scheduler checks the camera between regions and skips obsolete requests. Eight pairs of launches alternated order, each with an empty SQLite cache. Each launch ran two warmups and seven timed jumps. The table pools 56 samples per build and fixture. The p95 is the 54th fastest sample. Results for the simpler fixture overlap substantially.

To run the current implementation, use a fresh PowerShell session and an unused output directory. Allow 9 GiB for the terrain fixture. To repeat on the larger fixture, omit `--terrain`, change `--side` to 64 and allow 17 GiB.

```powershell
cargo run --release --locked -- -m fixture --side 46 --terrain -o target/jump-world
$env:MCA_SELECTOR_BENCH_WORLD = (Resolve-Path target/jump-world).Path
$env:RAYON_NUM_THREADS = '12'
$env:LOCALAPPDATA = (New-Item -ItemType Directory -Path "target/jump-$([guid]::NewGuid())").FullName
cargo test --release --locked --bin mca-selector zoom_during_activity -- --ignored --nocapture
```

## First search after preview 16

The development build reads common metadata directly and skips unrelated tags without allocating a path for each chunk. On the [MCWorldLib sample](testing.md#imports-and-split-worlds), all fields matched the previous Serde reader. Reading 1,967 decompressed chunks took a median 6.13 ms, down from 7.85 ms. Set `MCA_SELECTOR_ENTITY_FIXTURE` to the sample copy and run `cargo test --release --locked --lib measure_metadata_projection -- --ignored --nocapture` to repeat the 20 alternating pairs after one warmup.

These Windows CLI medians include launch, decompression and writing the CSV. Each run used one worker and a fresh process. The first comparison used a warmup and all six launch orders of the three programs. All selections matched.

| Fixture and filter | Preview 16 ms | Development ms | Java 2.9 ms |
|---|---:|---:|---:|
| 147,456 single-state chunks, `InhabitedTime < 1200` | 348.06 | 336.72 | 1,601.75 |
| 16,384 terrain chunks, `InhabitedTime < 1200` | 122.23 | 105.37 | 920.89 |
| MCWorldLib, `LastUpdate > 0` | 101.13 | 111.57 | 1,035.12 |

The slower result on MCWorldLib did not repeat consistently. In a second comparison of just the Rust builds, each ran first in 15 of 30 timed pairs after two warmup pairs. The development build ran faster in 26 pairs on MCWorldLib (73.16 to 71.26 ms), 20 on terrain (81.14 to 77.77 ms) and 27 on the single-state fixture (324.49 to 300.61 ms). The shuffled two-counter edit showed little change, winning 17 of 30 pairs. All 64 copies matched the files from the independently checked edit.

Use the [fixture commands](#reproduce-the-cli-benchmarks) with `-BaselineRust PATH_TO_PREVIEW_16_CLI` and `-Rust PATH_TO_DEVELOPMENT_CLI` for the three-program comparison. Supply `-Query 'LastUpdate > 0'` for MCWorldLib.

## Regions with two values

For a field with two distinct values in a region, the desktop can keep both values and a 128-byte mask. A shorter list of nonzero slots still takes priority. A separate mask tracks missing numeric fields. This affects repeat searches on an open world. The SQLite file format stays the same.

The [test before the change](https://github.com/vetoul/mca-selector-rust/commit/bf3be5bb7aded39f8910db8383e7256671be210a) and [the new index](https://github.com/vetoul/mca-selector-rust/commit/9995bb5aa8f5bfb6182912825709a29d766a0355) each packed 4,096 regions. The table shows old → new results, including both controls. Sizes count row storage and allocated payloads. They exclude allocator overhead.

| Values per region | Index KiB | Build ms | Scan µs |
| --- | ---: | ---: | ---: |
| Two status codes | 4,256 → 672 | 6.92 → 6.26 | 4,326 → 51 |
| Data versions 1343 and 4189 | 8,352 → 672 | 6.15 → 6.26 | 4,090 → 51 |
| Activity of 0 or 180,000 ticks | 16,544 → 672 | 5.63 → 6.15 | 4,290 → 51 |
| Two values across 576 occupied slots | 2,464 → 672 | 8.27 → 8.39 | 3,077 → 51 |
| Mostly zero, rare nonzero values | 416 → 416 | 7.37 → 6.40 | 99 → 105 |
| Varied activity from 0 to 11,999 | 8,352 → 8,352 | 6.34 → 6.25 | 4,288 → 4,268 |

Run `cargo test --release --locked --no-default-features --lib measure_mixed_regions -- --ignored --nocapture` at each revision. On Windows with a Core i9-14900K, we alternated the two test binaries on one logical processor for 24 measured pairs after a warmup pair. Each process checked every result mask and reported the median of 11 scans after two warmups. The table uses medians across launches. This measures index operations in memory. World reads, revision checks, combining regions and drawing the map are separate.

## Repeated numeric filters

These measurements compare two Rust index layouts. This earlier benchmark used a single field. [Recent fields now share the same memory limit](#combined-filters-after-preview-18). The old layout stored a value for every slot in a nonconstant region. The new layout stores values only for generated chunks, using the world’s existing occupancy mask to recover coordinates.

| Chunks per region | Regions | Previous MiB | Current MiB | Previous ms | Current ms |
|---:|---:|---:|---:|---:|---:|
| 1,024 | 1,024 | 2.031 | 2.039 | 1.482 | 0.853 |
| 256 | 4,096 | 8.125 | 2.156 | 1.475 | 1.349 |
| 64 | 16,384 | 32.500 | 2.625 | 2.406 | 1.249 |
| 16 | 65,536 | 130.000 | 4.500 | 6.768 | 2.430 |

Each row covers 1,048,576 generated values stored as 16-bit offsets. Sizes include the vector and its payloads, excluding allocator overhead. Dense regions need eight more bytes per region for the length of the array. The benchmark bypasses the 32 MiB limit to measure both layouts. In the editor, the previous layout would discard the index in the last two cases and read the regions again.

The timings cover a single worker evaluating a threshold and counting the matches in memory. Eight pairs alternated launch order. The table reports the median of each build’s eight medians, each based on 11 thresholds after two warmups. Each run checked its counts against the input formula. To repeat the current measurements run `cargo test --release --locked --no-default-features --lib measure_column_layout -- --ignored --nocapture`.

A separate 12-worker test used 4,194,304 generated chunks on disk. After building an 8.156 MiB index, changing the InhabitedTime threshold took a median 5.50 ms including file metadata checks. Reading the regions again took 1,609.31 ms. Ten pairs alternated order after a warmup. Both selections matched the generator’s coordinate formula for every chunk in all 11 runs. This test excludes drawing, selection history and CSV output.

```powershell
$env:MCA_SELECTOR_SCALE_FIXTURE = (Resolve-Path target/scale-world).Path # generated with --side 64
$env:RAYON_NUM_THREADS = '12'
cargo test --release --locked --no-default-features --test filter_index time_threshold_edits -- --ignored --nocapture
```

On the six-region [MCWorldLib sample](testing.md#imports-and-split-worlds), adjusting `#Entities` with six workers took a median 0.234 ms with the index and 17.355 ms with a new scan. The index occupied 2,207 bytes. After a warmup, ten threshold changes alternated execution order. The test compares every selected coordinate and checks the number of matches against independently counted entity lists. To repeat it, point `MCA_SELECTOR_ENTITY_FIXTURE` at a copy of the sample, set `RAYON_NUM_THREADS` to 6 and run `cargo test --release --locked --test filter_index time_entity_thresholds -- --ignored --nocapture`.

### Two bounds on the same field

On the same 4,194,304-chunk fixture with 12 workers, changing both limits of an InhabitedTime range took a median **6.58 ms** with the index and **1,811.12 ms** with a fresh Rust scan. The first indexed search took 2,014 ms to read and pack the values. The index used 8,552,448 bytes. The test alternates which path runs first for ten measured pairs after a warmup pair. It checks every coordinate against the generator’s tick formula, shown below. These timings exclude rendering and CSV output. File revision checks are included in the indexed times. To repeat, use the command above with `time_range_edits` in place of `time_threshold_edits`.

A separate **fresh process** comparison used `InhabitedTime >= 400 AND InhabitedTime < 1200` on 147,456 generated chunks (`--side 12`). Both CLIs ran with one processing worker, one warmup pair and six timed pairs in alternating order on the Windows machine described above. From launch through CSV output and exit, Rust took a median **376.53 ms** and Java 2.9 took **1,631.24 ms**. Median peak working sets were 13.02 MiB and 703.31 MiB respectively. All 14 CSVs matched the same 9,836 coordinates. For an independent check, take X and Z from −192 through 191 and keep rows where `(193 × X + 317 × Z) mod 12000` is between 400 inclusive and 1200 exclusive, using the nonnegative remainder.

```powershell
./target/release/mca-selector.exe -m fixture --side 12 -o target/range-world
./scripts/benchmark.ps1 -World target/range-world -Rust target/release/mca-selector.exe -Jar $jar -Threads 1 -Runs 6 -Query 'InhabitedTime >= 400 AND InhabitedTime < 1200'
```

## Clearing the map cache

Eight pairs of Rust release builds alternated launch order. For a sparse overview spanning 8,510,641 region columns, the UI previously spent a median 85.22 ms looking up two regions. Capturing the four bounds took less than a microsecond. This measures only the UI preparation step, excluding pending renders, SQLite and redrawing. The new test batches 16,384 snapshots per timing sample for clock resolution.

In a separate temporary SQLite cache with 2,048 detail images and 8,192 previews, clearing a single region with two images fell from 1.109 to 0.127 ms. Each launch used the median of 19 clears after three warmups. Clearing the remaining 2,516 images in that dimension fell from 61.56 to 58.17 ms. Each run verified the other world still had 7,680 entries. These timings use synthetic 8 KiB and 1 KiB payloads.

The editor now looks up each display variant before clearing the view. Earlier versions scanned the entire coordinate index above 32 selected regions. Inverted clears still walk the stored keys and keep at most 256 targets in memory at a time.

| Scope | Before (ms) | Indexed (ms) |
| --- | ---: | ---: |
| One visible region | 18.733 | 0.262 |
| 1 selected region | 0.231 | 0.238 |
| 32 selected regions | 1.635 | 1.671 |
| 33 selected regions | 24.869 | 1.640 |
| 256 selected regions | 65.428 | 43.349 |
| Inverted selection | 464.789 | 480.651 |

These are medians from eight alternating launch pairs on Windows. Both `bc8442b` and the indexed version at `e10846c` used the same updated timing test. Each process created a fresh SQLite database with 65,536 coordinate rows, 2,048 detail entries and 2,048 previews. The coordinate rows use the same display-independent key as the app. An earlier test used longer display keys for every table. Small payloads isolate index traversal. Each view or positive selection used two warmups and nine timed clears. The inverted case ran once per database and varied between launches. The test checks remaining row counts and excludes redrawing.

```powershell
cargo test --release --locked --bin mca-selector time_visible_clear -- --ignored --nocapture
cargo test --release --locked --no-default-features --test cache_clear time_cached_regions -- --ignored --nocapture
cargo test --release --locked --test cache_clear time_indexed_clear -- --ignored --nocapture
```

## Reproduce the CLI benchmarks

Use new output paths. Run from the repository root in PowerShell 7 with the reference JAR available locally. The import and field checks need Python, NumPy and nbtlib. For images, install FFmpeg and set `$mods` to the JavaFX 21 module path. To compare the preview, set `$exe` to the extracted `mca-selector-cli.exe` and pass `-Rust $exe` to the benchmark commands.

```powershell
cargo build --release --locked
$exe = "target/release/mca-selector.exe"
$jar = "path/to/mcaselector-2.9.jar"
& $exe -m fixture --side 12 -o target/bench-world
./scripts/benchmark.ps1 -Jar $jar -World target/bench-world -Threads 1
./scripts/benchmark.ps1 -Jar $jar -ChangeFixture Counters -Side 4 -Threads 1 -WriteThreads 4
& $exe -m fixture --side 4 --terrain -o target/bench-isles
python scripts/benchmark_import.py $exe $jar target/bench-isles
& $exe -m select -w target/bench-isles -q "InhabitedTime >= 1200" -o target/export.csv
./scripts/benchmark.ps1 -Jar $jar -World target/bench-isles -ExportSelection target/export.csv
Get-ChildItem target/bench-isles/region -Filter "*.mca" | ForEach-Object {
    $_.BaseName.Substring(2).Replace(".", ";")
} | Set-Content -Encoding utf8 target/surface.csv
./scripts/benchmark.ps1 -Jar $jar -World target/bench-isles -ImageSelection target/surface.csv -JavaFxModulePath $mods
```

Use `-QuerySelection` to search inside an existing CSV. This example checks the first chunk in every region. Add `-BaselineRust path/to/previous-cli.exe` to compare two Rust builds with Java in all six launch orders. On Windows, `ReadOps` and `ReadMiB` cover the [entire process](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-io_counters), including startup and cached reads. Physical disk traffic can differ.

```powershell
Get-ChildItem target/bench-world/region -Filter "r.*.*.mca" | ForEach-Object {
    $rx, $rz = [int[]]$_.BaseName.Substring(2).Split(".")
    "$rx;$rz;$($rx * 32);$($rz * 32)"
} | Set-Content -Encoding utf8 target/sparse.csv
./scripts/benchmark.ps1 -Rust $exe -Jar $jar -World target/bench-world -Threads 1 -QuerySelection target/sparse.csv -Query "InhabitedTime < 6000"
```

For the pre-1.13 search, download the pinned [FastAnvil 1.12 sample](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.12.chunk). The fixture builder verifies its Git blob ID and copies the terrain to 4,096 chunk positions. This repeated sample measures numeric block decoding. Use it only for read benchmarks.

```powershell
python scripts/legacy_fixture.py path/to/1.12.chunk target/bench-legacy
./scripts/benchmark.ps1 -Rust $exe -Jar $jar -World target/bench-legacy -Query "Palette contains stone"
& $exe --process-threads 1 -w target/bench-legacy -m sum --overlay-type "#Blocks" --overlay-data stone
```

The expected sum is 52,113,408. Each of the four regions fits on a single line of the selection CSV.

The counters comparison generates a separate world, shuffles its sectors and sets both `InhabitedTime` and `LastUpdate`. It checks every chunk against the expected tags and timestamp. For the Rust output it also checks the decompressed bytes, including tag order.

Use `--side 32` and `--side 64` for the larger selections. Pass `-TimeoutSeconds 180` for the largest world. Allow at least 17 GiB of free space for that fixture. To compare import implementations, generate a shuffled copy with `scripts/shuffle_fixture.py`, then supply `--baseline PATH_TO_EARLIER_RUST_EXE --baseline-only --runs 14` to the import check.
