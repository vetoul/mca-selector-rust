# Windows performance checks

## Windows preview 16

The packaged Rust CLI and [MCA Selector 2.9](https://github.com/Querz/mcaselector/releases/tag/2.9) ran on the same Windows 11 Pro machine with a Core i9-14900K, 64 GiB RAM, an RTX 4090 and JDK 24. Each pair used the same generated data, one processing worker and four writers for file operations. Each row shows medians for five timed pairs after one warmup pair. The tools alternated launch order.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Select from 4,194,304 chunks | 19,419.71 | 63,271.71 | 3.26× | 15.44 | 942.48 |
| Select from 147,456 chunks | 339.69 | 1,572.14 | 4.63× | 13.07 | 702.30 |
| Find stone in 4,096 legacy chunks | 147.28 | 1,009.66 | 6.86× | 13.59 | 436.14 |
| Render a 2,048 × 2,048 surface PNG | 586.26 | 2,785.16 | 4.75× | 26.30 | 675.40 |
| Export 14,750 chunks | 104.11 | 761.80 | 7.32× | 9.47 | 228.56 |
| Set two fields in 16,384 shuffled chunks | 202.16 | 931.27 | 4.61× | 14.01 | 570.44 |

All 36 pairs agreed on the checked output. The activity filters returned 419,428 and 14,758 CSV rows. A separate stone filter selected four complete regions containing 4,096 copies of a pinned FastAnvil 1.12 chunk. The 4,194,304 RGBA pixels and all 16 exported files matched. The field edits preserved timestamps and matched the expected typed NBT in every chunk.

The timer runs from launch through process exit. Peak working set was sampled every 5 ms. Image pairs used fresh application caches. The OS file cache can affect large scans. Compare within each pair. These CLI measurements do not predict every save or GUI latency. See [reproduction commands](benchmarks.md#reproduce-the-cli-benchmarks) for fixture generation.

In a separate [desktop zoom test](benchmarks.md#zooming-during-a-scan) during an activity scan, all four center tiles reached full resolution in a median 20.15 ms on 4,194,304 single-state chunks and 21.11 ms on 2,166,784 terrain chunks. Each world had two warmups and seven timed jumps.

<details>
<summary>All five timed pairs and executable hashes</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Select from 4,194,304 chunks | 1 | 18,304.13 / 15.59 | 62,441.22 / 739.09 |
| Select from 4,194,304 chunks | 2 | 19,419.71 / 15.44 | 62,272.44 / 738.21 |
| Select from 4,194,304 chunks | 3 | 19,909.78 / 15.77 | 63,271.71 / 943.41 |
| Select from 4,194,304 chunks | 4 | 18,558.48 / 15.01 | 66,021.37 / 954.66 |
| Select from 4,194,304 chunks | 5 | 20,006.66 / 15.42 | 66,106.63 / 942.48 |
| Select from 147,456 chunks | 1 | 352.72 / 13.07 | 1,538.34 / 696.16 |
| Select from 147,456 chunks | 2 | 355.58 / 13.07 | 1,572.14 / 702.30 |
| Select from 147,456 chunks | 3 | 339.69 / 13.06 | 1,544.16 / 694.31 |
| Select from 147,456 chunks | 4 | 335.95 / 13.07 | 1,959.84 / 703.21 |
| Select from 147,456 chunks | 5 | 329.37 / 14.62 | 1,591.57 / 703.50 |
| Find stone in 4,096 legacy chunks | 1 | 219.35 / 13.59 | 1,152.91 / 436.14 |
| Find stone in 4,096 legacy chunks | 2 | 144.02 / 13.52 | 1,008.27 / 439.15 |
| Find stone in 4,096 legacy chunks | 3 | 147.28 / 13.64 | 1,009.66 / 434.46 |
| Find stone in 4,096 legacy chunks | 4 | 136.35 / 13.66 | 1,024.87 / 444.36 |
| Find stone in 4,096 legacy chunks | 5 | 153.28 / 13.58 | 978.50 / 435.45 |
| Render a 2,048 × 2,048 surface PNG | 1 | 586.26 / 26.30 | 2,851.84 / 674.84 |
| Render a 2,048 × 2,048 surface PNG | 2 | 834.19 / 26.30 | 2,774.01 / 683.46 |
| Render a 2,048 × 2,048 surface PNG | 3 | 589.21 / 26.29 | 2,811.56 / 686.56 |
| Render a 2,048 × 2,048 surface PNG | 4 | 564.21 / 26.32 | 2,785.16 / 675.40 |
| Render a 2,048 × 2,048 surface PNG | 5 | 554.60 / 26.16 | 2,778.36 / 674.43 |
| Export 14,750 chunks | 1 | 229.97 / 13.43 | 962.74 / 228.56 |
| Export 14,750 chunks | 2 | 104.11 / 9.47 | 753.83 / 229.25 |
| Export 14,750 chunks | 3 | 104.50 / 8.52 | 761.80 / 222.29 |
| Export 14,750 chunks | 4 | 96.15 / 4.14 | 769.31 / 236.04 |
| Export 14,750 chunks | 5 | 100.72 / 13.43 | 727.71 / 225.95 |
| Set two fields in 16,384 shuffled chunks | 1 | 175.48 / 14.08 | 979.62 / 567.35 |
| Set two fields in 16,384 shuffled chunks | 2 | 202.16 / 14.02 | 921.07 / 570.44 |
| Set two fields in 16,384 shuffled chunks | 3 | 209.20 / 14.01 | 1,415.42 / 570.81 |
| Set two fields in 16,384 shuffled chunks | 4 | 219.34 / 14.01 | 931.27 / 568.69 |
| Set two fields in 16,384 shuffled chunks | 5 | 188.92 / 14.01 | 904.92 / 573.33 |

- Windows CLI SHA-256 `6014c6b6c10fc37996e2d018892c268a2c39012df433e6263340c988354caf39`
- Reference JAR SHA-256 `8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267`

</details>

### Same-block replacement

On the 16,384-chunk terrain fixture, copying a world with `ReplaceBlocks=stone=stone` took a median 72.70 ms in preview 16 and 160.30 ms in [preview 15](#windows-preview-15). This rule leaves the blocks unchanged, so the new build can copy records without decoding them. This measures an identity rule only.

Each CLI ran `-m change -w target/bench-isles --fields ReplaceBlocks=stone=stone --process-threads 1 --write-threads 4 -o NEW_FOLDER` once to warm up and ten times in alternating order. Timing covers launch through exit. All 17 files in each of the 22 copies and in the source matched the original SHA-256 hashes.

### Pre-1.13 block counts

On the 4,096-chunk fixture, preview 15 counted 52,113,408 stone blocks in a median 131.92 ms, compared with 144.33 ms in [preview 14](#windows-preview-14). The lookup table now uses a 16-bit mask per ID and skips plant lookups for unrelated filters. For a lilac search, the median increased from 182.59 to 190.45 ms. Both builds found the same four complete regions in that search. For each test we used one processing thread, ran one warmup pair and timed seven pairs, alternating launch order. These two measurements include launch and output.

### Searches after preview 15

On the same Windows machine, the development CLI skips numeric sections that lack the requested ID for simple membership tests. It still checks section layouts and validates block entities before returning a match. Full palette comparisons skip repeated groups of eight blocks when the states are independent of their neighbors.

| FastAnvil 1.12 workload | Preview 15 | Development |
|---|---:|---:|
| Find lilac | 191.07 ms | 123.06 ms |
| Find stone | 191.56 ms | 119.84 ms |
| Find diamond blocks (absent) | 193.80 ms | 110.77 ms |
| Find both stone and lilac | 193.55 ms | 182.23 ms |
| Count stone (control) | 127.72 ms | 121.53 ms |

Each row gives the median of 15 timed pairs after one warmup pair, with alternating launch order and one processing worker. Every run returned the expected CSV or count. The separate counting path was unchanged. Its times provide a sense of run-to-run variation. The development CLI had SHA-256 `9cdecc16d37f7ecd52ea52a3df0f530926c997af51ebe35135ce1be14cce7cb6`.

Using the fixture [below](benchmarks.md#reproduce-the-cli-benchmarks) and Python 3.11 or newer, run `python scripts/benchmark_legacy.py PATH_TO_PREVIEW_15 PATH_TO_DEVELOPMENT_CLI target/bench-legacy --runs 15`.

A second run compared [the build before banner support](https://github.com/vetoul/mca-selector-rust/commit/b85f684) with the new two-ID scan for block entities. On the same 4,096 chunks, median times fell from 127.72 to 120.36 ms for lilac, 122.62 to 116.74 ms for stone, 111.56 to 103.67 ms for absent diamond blocks and 184.02 to 177.01 ms for both stone and lilac. Counting stone took 126.90 and 123.33 ms respectively. All 85 pairs (one warmup and 16 timed pairs per workload) returned the expected selection or count of 52,113,408. This fixture tests the cost of checking for special blocks in ordinary terrain.

## Windows preview 15

The packaged Rust CLI and [MCA Selector 2.9](https://github.com/Querz/mcaselector/releases/tag/2.9) ran on the same Windows 11 Pro machine with a Core i9-14900K, 64 GiB RAM, an RTX 4090 and JDK 24. Each pair used the same generated data, one processing worker and four writers for file operations. Each row shows medians for five timed pairs after one warmup pair. The tools alternated launch order.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Select from 4,194,304 chunks | 19,498.48 | 63,427.06 | 3.25× | 15.20 | 944.08 |
| Select from 147,456 chunks | 373.32 | 1,651.49 | 4.42× | 13.08 | 702.59 |
| Find stone in 4,096 legacy chunks | 230.22 | 1,064.92 | 4.63× | 13.50 | 436.95 |
| Render a 2,048 × 2,048 surface PNG | 564.82 | 2,821.95 | 5.00× | 26.30 | 676.95 |
| Export 14,750 chunks | 98.34 | 793.50 | 8.07× | 12.38 | 236.57 |
| Set two fields in 16,384 shuffled chunks | 193.39 | 953.15 | 4.93× | 14.01 | 570.26 |

All 36 pairs agreed on the checked output. The activity filters returned 419,428 and 14,758 CSV rows. A separate stone filter selected four complete regions containing 4,096 copies of a pinned FastAnvil 1.12 chunk. The 4,194,304 RGBA pixels and all 16 exported files matched. The field edits preserved timestamps and matched the expected typed NBT in every chunk.

The timer runs from launch through process exit. Peak working set was sampled every 5 ms. Image pairs used fresh application caches. The OS file cache can affect large scans. Compare within each pair. These CLI measurements do not predict every save or GUI latency. See [zooming during a scan](benchmarks.md#zooming-during-a-scan) for the separate desktop test and [reproduction commands](benchmarks.md#reproduce-the-cli-benchmarks) for fixture generation.

<details>
<summary>All five timed pairs and executable hashes</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Select from 4,194,304 chunks | 1 | 19,144.60 / 15.12 | 63,427.06 / 952.21 |
| Select from 4,194,304 chunks | 2 | 18,275.39 / 15.81 | 60,293.19 / 952.85 |
| Select from 4,194,304 chunks | 3 | 19,955.45 / 15.11 | 61,850.69 / 944.08 |
| Select from 4,194,304 chunks | 4 | 19,498.48 / 16.22 | 65,218.13 / 941.57 |
| Select from 4,194,304 chunks | 5 | 19,904.80 / 15.20 | 65,667.19 / 943.64 |
| Select from 147,456 chunks | 1 | 345.33 / 13.08 | 1,656.67 / 696.10 |
| Select from 147,456 chunks | 2 | 373.32 / 13.07 | 1,658.82 / 702.24 |
| Select from 147,456 chunks | 3 | 376.22 / 13.10 | 1,630.22 / 703.21 |
| Select from 147,456 chunks | 4 | 357.44 / 13.07 | 1,651.49 / 702.59 |
| Select from 147,456 chunks | 5 | 374.67 / 13.09 | 1,597.15 / 703.12 |
| Find stone in 4,096 legacy chunks | 1 | 210.43 / 13.49 | 1,053.99 / 443.33 |
| Find stone in 4,096 legacy chunks | 2 | 211.21 / 13.50 | 1,064.92 / 449.66 |
| Find stone in 4,096 legacy chunks | 3 | 230.22 / 13.51 | 990.06 / 433.30 |
| Find stone in 4,096 legacy chunks | 4 | 266.01 / 13.52 | 1,065.63 / 436.95 |
| Find stone in 4,096 legacy chunks | 5 | 260.01 / 13.50 | 1,164.79 / 435.21 |
| Render a 2,048 × 2,048 surface PNG | 1 | 563.70 / 26.30 | 2,774.80 / 676.68 |
| Render a 2,048 × 2,048 surface PNG | 2 | 564.81 / 26.30 | 2,821.95 / 676.95 |
| Render a 2,048 × 2,048 surface PNG | 3 | 572.06 / 26.29 | 2,949.41 / 689.34 |
| Render a 2,048 × 2,048 surface PNG | 4 | 572.11 / 26.30 | 2,881.07 / 707.52 |
| Render a 2,048 × 2,048 surface PNG | 5 | 564.82 / 26.54 | 2,815.27 / 674.42 |
| Export 14,750 chunks | 1 | 99.47 / 12.45 | 747.47 / 230.06 |
| Export 14,750 chunks | 2 | 98.34 / 12.38 | 813.70 / 236.84 |
| Export 14,750 chunks | 3 | 103.19 / 12.38 | 776.84 / 227.00 |
| Export 14,750 chunks | 4 | 94.80 / 9.66 | 806.76 / 236.57 |
| Export 14,750 chunks | 5 | 96.04 / 3.15 | 793.50 / 239.66 |
| Set two fields in 16,384 shuffled chunks | 1 | 188.51 / 14.01 | 956.32 / 570.26 |
| Set two fields in 16,384 shuffled chunks | 2 | 193.39 / 14.07 | 952.67 / 564.50 |
| Set two fields in 16,384 shuffled chunks | 3 | 207.71 / 14.01 | 986.41 / 567.64 |
| Set two fields in 16,384 shuffled chunks | 4 | 195.65 / 14.01 | 953.15 / 571.75 |
| Set two fields in 16,384 shuffled chunks | 5 | 192.65 / 14.01 | 950.40 / 573.76 |

- Windows CLI SHA-256 `35fa2b1fce73c1871e4d87d4df9b050f4b4a08bd87696d9fb1e49b23c4919a13`
- Reference JAR SHA-256 `8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267`

</details>

## Windows preview 14

The packaged Rust CLI and [MCA Selector 2.9](https://github.com/Querz/mcaselector/releases/tag/2.9) ran on the same Windows 11 Pro machine with a Core i9-14900K, 64 GiB RAM, an RTX 4090 and JDK 24. Each pair used the same generated data, one processing worker and four writers for file operations. Each row shows medians for five timed pairs after one warmup pair. The tools alternated launch order.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Select from 4,194,304 chunks | 17,152.76 | 59,368.42 | 3.46× | 15.77 | 739.61 |
| Select from 147,456 chunks | 365.70 | 1,665.59 | 4.55× | 13.02 | 705.38 |
| Render a 2,048 × 2,048 surface PNG | 569.05 | 2,834.41 | 4.98× | 26.30 | 677.87 |
| Export 14,750 chunks | 105.58 | 766.29 | 7.26× | 13.43 | 226.60 |
| Set two fields in 16,384 shuffled chunks | 198.77 | 965.09 | 4.86× | 14.00 | 572.33 |

All 30 pairs agreed on the checked output. The selections returned 419,428 and 14,758 CSV rows. The 4,194,304 RGBA pixels and all 16 exported files matched. The field edits preserved timestamps and matched the expected typed NBT in every chunk.

The timer runs from launch through process exit. Peak working set was sampled every 5 ms. Image pairs used fresh application caches. The OS file cache can affect large scans. Compare within each pair. These CLI measurements do not predict every save or GUI latency. See [zooming during a scan](benchmarks.md#zooming-during-a-scan) for the separate desktop test and [reproduction commands](benchmarks.md#reproduce-the-cli-benchmarks) for fixture generation.

<details>
<summary>All five timed pairs and executable hashes</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Select from 4,194,304 chunks | 1 | 16,472.87 / 15.78 | 59,368.42 / 739.08 |
| Select from 4,194,304 chunks | 2 | 17,152.76 / 15.77 | 59,155.32 / 945.32 |
| Select from 4,194,304 chunks | 3 | 16,581.48 / 15.02 | 59,383.72 / 949.10 |
| Select from 4,194,304 chunks | 4 | 17,175.45 / 15.78 | 59,132.39 / 738.90 |
| Select from 4,194,304 chunks | 5 | 17,220.44 / 15.02 | 59,740.75 / 739.61 |
| Select from 147,456 chunks | 1 | 352.32 / 13.05 | 1,665.59 / 706.01 |
| Select from 147,456 chunks | 2 | 365.70 / 13.01 | 1,677.80 / 707.83 |
| Select from 147,456 chunks | 3 | 350.21 / 13.02 | 1,626.22 / 703.81 |
| Select from 147,456 chunks | 4 | 377.81 / 13.02 | 1,872.20 / 705.38 |
| Select from 147,456 chunks | 5 | 374.59 / 13.03 | 1,607.79 / 698.89 |
| Render a 2,048 × 2,048 surface PNG | 1 | 568.86 / 26.33 | 2,834.41 / 671.75 |
| Render a 2,048 × 2,048 surface PNG | 2 | 569.33 / 26.30 | 2,793.04 / 669.62 |
| Render a 2,048 × 2,048 surface PNG | 3 | 568.48 / 26.17 | 2,917.80 / 687.71 |
| Render a 2,048 × 2,048 surface PNG | 4 | 592.47 / 26.28 | 2,822.62 / 677.87 |
| Render a 2,048 × 2,048 surface PNG | 5 | 569.05 / 26.58 | 2,845.59 / 682.39 |
| Export 14,750 chunks | 1 | 105.58 / 13.43 | 773.23 / 226.60 |
| Export 14,750 chunks | 2 | 110.79 / 13.39 | 836.25 / 239.16 |
| Export 14,750 chunks | 3 | 99.74 / 11.62 | 756.19 / 221.09 |
| Export 14,750 chunks | 4 | 94.72 / 14.53 | 766.29 / 220.06 |
| Export 14,750 chunks | 5 | 114.23 / 13.44 | 754.30 / 228.55 |
| Set two fields in 16,384 shuffled chunks | 1 | 187.82 / 13.98 | 965.09 / 572.61 |
| Set two fields in 16,384 shuffled chunks | 2 | 207.70 / 14.00 | 936.45 / 572.33 |
| Set two fields in 16,384 shuffled chunks | 3 | 193.46 / 14.96 | 997.80 / 570.92 |
| Set two fields in 16,384 shuffled chunks | 4 | 198.77 / 13.99 | 903.76 / 573.03 |
| Set two fields in 16,384 shuffled chunks | 5 | 208.31 / 14.00 | 989.66 / 571.86 |

- Windows CLI SHA-256 `f89386c605178f15b3151c65fb4bbd9d223bfd470498abab9708de460d3e3470`
- Reference JAR SHA-256 `8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267`

</details>

## Structure selection after preview 13

This test measures the part of **Include connected structures** that joins structure starts to references and expands the current selection. It starts after NBT decoding. It does not measure opening the world or rendering a frame. The comparison uses two Rust implementations in one release test binary. Both read the same generated input in separate processes. An independent expected mask checks every result.

| Links across 1,048,576 chunks | Sorted edges ms | Adaptive ms | Sorted peak MiB | Adaptive peak MiB |
|---|---:|---:|---:|---:|
| Dense, 1,047,552 links | 83.718 | 23.264 | 56.69 | 32.94 |
| Sparse, 32,736 links | 4.096 | 4.143 | 9.05 | 9.04 |

Each row of the generated grid has 128 linked groups of eight chunks. Groups join the previous group across region boundaries, including negative coordinates. The dense test seeds alternate rows and expects 524,288 chunks. The sparse test uses only every 32nd row and expects 32,768 chunks. When there is at most one link per eight generated chunks the adaptive path retains the sorted edges. Otherwise it groups connected chunks by size, shortens the paths as it goes and reuses the last region lookup.

Windows x64, 32 Rayon threads. These are medians of seven alternating pairs after a warmup. The dense time ranges were 82.556–85.959 ms and 22.766–23.887 ms. Sparse ranges overlapped at 3.969–4.437 ms and 4.073–4.353 ms. Working sets cover the whole test process, including fixture creation. The harness samples the OS peak every 2 ms. Reproduce from the checkout in PowerShell 7.

```powershell
./scripts/benchmark_structures.ps1
./scripts/benchmark_structures.ps1 -Sparse
```

## Windows preview 13

The final package was built from `b496c93`. After the first candidate, I changed how the reader checks final record padding, added entity-copy and nested position handling, and added a session index for desktop filters. I reran all 13 CLI comparisons on the extracted executables with the same Windows host, one processing worker, four writers, Java 2.9 JAR, JavaFX modules, fixtures, alternating run order and verification procedure described under **Windows preview 13 candidate**. Times include startup and writing the result. Working sets were sampled every 5 ms. Each row shows the median of five timed pairs after a warmup.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 373.46 | 1610.68 | 4.31× | 12.95 | 701.25 |
| Surface PNG, 16,384 generated chunks | 714.40 | 2859.89 | 4.00× | 26.54 | 683.80 |
| Surface PNG, 225 full 1.19.4 chunks | 339.39 | 2567.17 | 7.56× | 22.14 | 298.78 |
| Chunk export, 14,758 selected chunks | 277.01 | 879.70 | 3.18× | 13.58 | 234.02 |
| Selection, 1,048,576 generated chunks | 2172.86 | 8842.86 | 4.07× | 13.44 | 1184.72 |
| Selection, 4,194,304 generated chunks | 16366.01 | 63096.14 | 3.86× | 15.70 | 943.09 |
| Selection, 147,456 shuffled chunks | 356.87 | 1726.91 | 4.84× | 12.96 | 702.89 |
| Surface PNG, 16,384 shuffled chunks | 709.26 | 2941.29 | 4.15× | 26.44 | 678.72 |
| Set timestamps, 16,384 shuffled chunks | 159.90 | 966.66 | 6.05× | 13.63 | 570.32 |
| Increment InhabitedTime by script, 16,384 shuffled chunks | 475.60 | 1552.97 | 3.27× | 16.04 | 440.47 |
| Smooth activity PNG, 16,384 generated chunks | 786.41 | 3088.36 | 3.93× | 26.64 | 701.95 |
| Surface PNG, rust-anvil r.11.-5 | 197.40 | 1643.77 | 8.33× | 21.05 | 357.02 |
| Surface PNG, rust-anvil r.8.-9 | 427.05 | 2965.03 | 6.94× | 23.55 | 462.48 |

All 78 pairs including warmups agreed on the checked outputs. The table covers specific CLI workloads. It does not measure all Minecraft versions, modded saves or interactive features.

### Repeated filters in the desktop engine

A separate test opened the 4,194,304-chunk generated fixture once, using 32 Rayon workers. It compared two ways of changing an InhabitedTime threshold. One rescanned the files. The other reused the numeric values captured by the previous query. After a warmup at 1,200 ticks, ten pairs alternated order. The timer included the index's file metadata check. The test excluded window drawing, selection history and saving a CSV. Both outputs also had to match a calculation from the generator's coordinate formula in every slot, a total of 46,137,344 checks including warmup.

| Filter path | Median ms | Range ms |
|---|---:|---:|
| Read chunks again | 1,105.94 | 782.78–1,216.30 |
| Reuse column | 5.98 | 4.07–6.91 |

The first indexed scan took 794.55 ms after the first fresh scan took 1,127.52 ms. The column retained 8,519,680 bytes (8.125 MiB) for its vector and packed values, excluding allocator overhead. The editor limits column storage to 32 MiB, skips partial indexes and drops the index on reload. Direct trim and export commands rescan the files. To reproduce with an existing `--side 64` fixture, set `MCA_SELECTOR_SCALE_FIXTURE` to the generated directory and run `cargo test --release --locked --test filter_index time_threshold_edits -- --ignored --nocapture`.

### Reader changes

In a separate single-worker comparison of `c6ea851` and `d3b6661`, four timed pairs after a warmup alternated build order. The million-chunk selection went from 2.27 s to 2.08 s and the four-million-chunk selection from 18.80 s to 17.50 s. The latter ranges overlapped (16.52–19.18 and 15.49–18.44 seconds). Every CSV was byte-identical. An eight-pair header-only scan showed little difference (169 and 171 ms).

### Desktop and validation

Using a fresh application profile and 32 workers, the packaged desktop indexed 4,194,304 generated chunks in 369 ms. The overview showed all 4,096 headers in 375 ms, with 85.85 MiB peak working set through readiness. The first filter, InhabitedTime below 1,200 ticks, selected 419,428 chunks in 1,656 ms. Changing the threshold to 6,000 ticks selected 2,097,148 chunks in 4.08 ms of background work. After F5 the same filter took 840 ms, returned the same selection count and logged a fresh scan. Peak working set reached 111.09 MiB. These single-run diagnostics exclude screen presentation and are separate from the paired tests.

The release suite passed 158 desktop-enabled tests and 114 overlapping headless tests. The three GPU cases, three Java clipboard checks and the scale test ran separately. The entity tests cover overlapping pastes, cross-region references, older UUID fields, vertical slices, another dimension at the same coordinates, swaps and failed edits. A separate nbtlib script verified five entities and a passenger in Java and Rust, including equipment, targets and a compass in a nested container. Earlier documented discrepancies with Java remain outside the paired tasks.

<details>
<summary>Paired measurements in milliseconds and MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 357.75 / 12.95 | 1631.04 / 693.20 |
| Selection | 2 | 389.48 / 12.94 | 1605.32 / 695.82 |
| Selection | 3 | 401.61 / 12.95 | 1608.09 / 701.42 |
| Selection | 4 | 373.46 / 12.96 | 1619.32 / 706.70 |
| Selection | 5 | 356.52 / 12.95 | 1610.68 / 701.25 |
| Generated PNG | 1 | 714.40 / 26.55 | 2789.71 / 683.80 |
| Generated PNG | 2 | 716.35 / 26.55 | 2932.71 / 707.24 |
| Generated PNG | 3 | 762.91 / 26.54 | 2859.89 / 675.62 |
| Generated PNG | 4 | 701.30 / 26.54 | 2767.99 / 674.17 |
| Generated PNG | 5 | 695.91 / 26.21 | 3028.96 / 706.34 |
| FastAnvil PNG | 1 | 330.86 / 22.18 | 2678.13 / 298.78 |
| FastAnvil PNG | 2 | 359.12 / 20.57 | 2558.01 / 310.54 |
| FastAnvil PNG | 3 | 339.39 / 22.14 | 2433.38 / 293.60 |
| FastAnvil PNG | 4 | 337.11 / 22.14 | 2567.17 / 309.38 |
| FastAnvil PNG | 5 | 353.61 / 20.62 | 2593.23 / 292.44 |
| Export | 1 | 258.69 / 13.58 | 908.98 / 234.02 |
| Export | 2 | 278.71 / 13.55 | 845.12 / 244.96 |
| Export | 3 | 296.86 / 13.59 | 1008.41 / 250.40 |
| Export | 4 | 277.01 / 13.55 | 879.70 / 222.22 |
| Export | 5 | 251.01 / 13.59 | 850.00 / 230.86 |
| Million-chunk selection | 1 | 2172.86 / 13.63 | 8842.86 / 1184.72 |
| Million-chunk selection | 2 | 2169.74 / 13.34 | 8760.25 / 1185.02 |
| Million-chunk selection | 3 | 2165.35 / 13.34 | 8814.38 / 1185.08 |
| Million-chunk selection | 4 | 2215.26 / 13.64 | 9147.33 / 941.96 |
| Million-chunk selection | 5 | 2261.16 / 13.44 | 8907.52 / 1181.92 |
| Four-million-chunk selection | 1 | 16995.76 / 15.66 | 62732.74 / 739.64 |
| Four-million-chunk selection | 2 | 16373.85 / 15.70 | 64123.07 / 943.57 |
| Four-million-chunk selection | 3 | 16129.76 / 16.89 | 64683.17 / 943.19 |
| Four-million-chunk selection | 4 | 16366.01 / 15.46 | 59074.87 / 943.09 |
| Four-million-chunk selection | 5 | 15262.02 / 15.83 | 63096.14 / 942.38 |
| Shuffled selection | 1 | 379.29 / 12.96 | 1810.33 / 704.77 |
| Shuffled selection | 2 | 349.02 / 12.96 | 1563.35 / 693.62 |
| Shuffled selection | 3 | 356.87 / 12.96 | 1665.52 / 704.13 |
| Shuffled selection | 4 | 354.18 / 12.96 | 1726.91 / 695.50 |
| Shuffled selection | 5 | 388.12 / 12.95 | 1779.32 / 702.89 |
| Shuffled PNG | 1 | 713.85 / 26.44 | 2941.29 / 707.71 |
| Shuffled PNG | 2 | 682.10 / 26.44 | 2792.88 / 676.12 |
| Shuffled PNG | 3 | 709.26 / 26.32 | 3165.11 / 678.72 |
| Shuffled PNG | 4 | 713.05 / 26.31 | 3179.50 / 688.06 |
| Shuffled PNG | 5 | 703.18 / 26.59 | 2805.63 / 675.29 |
| Timestamp | 1 | 159.55 / 12.34 | 984.74 / 572.75 |
| Timestamp | 2 | 159.32 / 14.24 | 966.66 / 566.93 |
| Timestamp | 3 | 161.56 / 13.63 | 991.89 / 570.32 |
| Timestamp | 4 | 159.90 / 13.61 | 947.60 / 564.63 |
| Timestamp | 5 | 172.95 / 13.66 | 928.65 / 573.69 |
| Script | 1 | 475.60 / 16.06 | 1552.97 / 444.93 |
| Script | 2 | 476.50 / 16.05 | 1517.49 / 424.41 |
| Script | 3 | 467.70 / 16.04 | 1571.39 / 440.47 |
| Script | 4 | 454.95 / 16.04 | 1480.80 / 443.05 |
| Script | 5 | 488.32 / 16.04 | 1558.14 / 429.39 |
| Smooth activity PNG | 1 | 777.90 / 26.48 | 3101.28 / 701.95 |
| Smooth activity PNG | 2 | 798.68 / 26.68 | 2995.32 / 704.41 |
| Smooth activity PNG | 3 | 789.81 / 26.36 | 3088.36 / 692.93 |
| Smooth activity PNG | 4 | 786.41 / 26.64 | 3107.96 / 697.77 |
| Smooth activity PNG | 5 | 776.32 / 26.66 | 3006.00 / 718.11 |
| Unpadded PNG | 1 | 197.39 / 20.98 | 1630.33 / 364.57 |
| Unpadded PNG | 2 | 182.36 / 21.12 | 1697.83 / 342.22 |
| Unpadded PNG | 3 | 203.83 / 21.05 | 1643.77 / 330.52 |
| Unpadded PNG | 4 | 197.40 / 20.99 | 1945.11 / 357.02 |
| Unpadded PNG | 5 | 198.03 / 21.06 | 1626.36 / 361.06 |
| Modern PNG | 1 | 436.10 / 22.52 | 3013.95 / 462.48 |
| Modern PNG | 2 | 427.05 / 24.87 | 3005.81 / 421.38 |
| Modern PNG | 3 | 429.46 / 22.41 | 2965.03 / 460.76 |
| Modern PNG | 4 | 416.98 / 26.46 | 2829.28 / 468.00 |
| Modern PNG | 5 | 419.11 / 23.55 | 2807.69 / 469.18 |

</details>

## Windows preview 13 candidate

This candidate predates the nested entity and item transfer changes. The Windows x64 executables and benchmark script came from `03249ed`. Tests ran on Windows 11 Pro build 26300, Intel Core i9-14900K (24 cores, 32 logical processors), 64 GiB RAM and an RTX 4090. Each workload used unmodified Java 2.9 on JDK 24 and the extracted Rust CLI with one processing worker and four writers for file operations. A warmup preceded five timed pairs, alternating launch order. Medians include process startup and output. Peak working sets were sampled every 5 ms. Image runs used fresh application caches. The OS file cache was shared across runs and could evict portions of the 16 GiB fixture.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 364.39 | 1605.03 | 4.40× | 12.95 | 702.15 |
| Surface PNG, 16,384 generated chunks | 714.72 | 2851.28 | 3.99× | 26.25 | 701.55 |
| Surface PNG, 225 full 1.19.4 chunks | 345.54 | 2570.95 | 7.44× | 20.68 | 313.83 |
| Chunk export, 14,758 selected chunks | 275.49 | 906.14 | 3.29× | 13.54 | 234.24 |
| Selection, 1,048,576 generated chunks | 2141.09 | 8838.91 | 4.13× | 13.65 | 941.34 |
| Selection, 4,194,304 generated chunks | 15234.95 | 61507.00 | 4.04× | 15.66 | 944.32 |
| Selection, 147,456 shuffled chunks | 347.57 | 1659.16 | 4.77× | 12.98 | 701.05 |
| Surface PNG, 16,384 shuffled chunks | 690.08 | 2853.60 | 4.14× | 26.24 | 683.65 |
| Set timestamps, 16,384 shuffled chunks | 159.28 | 940.50 | 5.90× | 13.61 | 568.60 |
| Increment InhabitedTime by script, 16,384 shuffled chunks | 480.41 | 1508.75 | 3.14× | 16.06 | 437.80 |
| Smooth activity PNG, 16,384 generated chunks | 767.51 | 3056.02 | 3.98× | 26.39 | 688.11 |
| Surface PNG, rust-anvil r.11.-5 | 194.37 | 1653.27 | 8.51× | 20.99 | 362.98 |
| Surface PNG, rust-anvil r.8.-9 | 417.64 | 2938.22 | 7.04× | 22.59 | 466.73 |

All 78 pairs including warmups agreed on the checked results. Selections matched by sorted CSV rows, including 419,428 rows in the largest result. The 144 exported files matched by relative path and SHA-256. Images matched by dimensions and decoded RGBA pixels. The smooth activity case covers all 4,194,304 pixels in a 2,048 × 2,048 export, with InhabitedTime ranging from 0 to 12,000 ticks. The CLI uses smooth overlays by default. The earlier wide-image development comparison below used the per-chunk style.

The largest scan ranged from 11.18 to 16.51 s in Rust and 58.64 to 61.86 s in Java. The Rust median increased from 11.42 s in the earlier preview 12 run to 15.23 s here. Those releases were measured separately, so the difference includes changes in cache state and other machine activity. The paired results establish the comparison against Java for this run.

I also ran the extracted clients from preview 12 and this candidate directly on the same 4,194,304 chunks with one worker, the same selection query, a warmup and four alternating timed pairs. All ten CSV files were byte-identical. Preview 12 took 16.326, 16.577, 16.457 and 16.712 seconds. This candidate took 16.724, 17.706, 16.050 and 17.630 seconds. The candidate's median was 4.0% slower (17.18 versus 16.52 seconds), with overlapping ranges. These measurements do not isolate a cause.

For the two changes, fresh copies of identical shuffled regions were prepared before timing. Java modified its disposable copy in place. Rust produced a separate world. An independent reader checked every timestamp and typed NBT tree against the intended change, level.dat, and the untouched Rust input. The timestamp operation preserved Rust's original compressed records. Generated chunks have one section each. Launch time is especially significant for the small real-world image. These are measurements of specific CLI tasks on this machine.

The two [rust-anvil samples](https://github.com/wurstmineberg/rust-anvil/tree/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/assets) were copied into separate temporary world folders under `region/`. Each full-region CSV contained one line, `11;-5` or `8;-9`. Use the image command below with the corresponding world and CSV, omitting `-ActivityOverlay`. All 524,288 pixels matched, including 2,941 previously transparent shadows. An independent NBT check of separate copies confirmed 896 single-field edits, 1,152 unchanged records and all 2,048 records after compaction.

To reproduce the smooth overlay comparison use the same four-by-four generated terrain world, full selection and JavaFX modules as the surface comparison. The edit commands generate their own inputs. See the change setup in preview 11 for dependencies.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -World $world -ImageSelection $selection -JavaFxModulePath $mods -ActivityOverlay -Threads 1
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -ChangeFixture Timestamp -Side 4 -Threads 1 -WriteThreads 4
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -ChangeFixture Script -Side 4 -Threads 1 -WriteThreads 4
```

### Desktop and validation

On a separate fresh profile the packaged Windows desktop indexed all 4,194,304 generated chunks in 384 ms using 32 workers. The new default overview showed occupancy from all 4,096 region headers in 389 ms, with a peak working set of 81.20 MiB through readiness. This view skips terrain rendering, so the timing is for a different workload from preview 12. After a drag selected 4,064,256 chunks, Ctrl+0 centered on the corner region and reached the next render callback in 1.54 ms. That interval excludes tile loading and screen presentation. Undo and redo restored the correct counts. Peak working set reached 127.68 MiB after zooming in and exercising selection history. This single desktop check is separate from the paired CLI runs.

The release build passed 145 desktop-feature tests and 101 in the overlapping CLI-only suite. Three GPU tests and three Java clipboard tests passed separately. Six extra image comparisons against Java matched all 6,162,432 decoded RGBA pixels. Independent validation also covered filters, three-layer edits, tag types, lighting and legacy saves. The documented Java 2.9 xPos, uniform-palette and custom-height discrepancies remain outside these timed tasks.

<details>
<summary>Paired measurements in milliseconds and MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 371.60 / 12.95 | 1647.72 / 702.72 |
| Selection | 2 | 363.50 / 12.96 | 1602.52 / 702.25 |
| Selection | 3 | 354.83 / 12.95 | 1576.29 / 695.21 |
| Selection | 4 | 367.74 / 12.96 | 1605.03 / 702.15 |
| Selection | 5 | 364.39 / 12.95 | 1643.84 / 700.46 |
| Generated PNG | 1 | 700.17 / 26.40 | 2958.32 / 706.14 |
| Generated PNG | 2 | 715.63 / 26.24 | 2840.44 / 701.55 |
| Generated PNG | 3 | 714.72 / 26.24 | 2873.50 / 678.00 |
| Generated PNG | 4 | 729.06 / 26.25 | 2782.90 / 673.19 |
| Generated PNG | 5 | 714.53 / 26.39 | 2851.28 / 707.82 |
| FastAnvil PNG | 1 | 338.44 / 21.89 | 2546.26 / 313.80 |
| FastAnvil PNG | 2 | 358.53 / 20.56 | 2491.51 / 317.66 |
| FastAnvil PNG | 3 | 394.30 / 20.68 | 2847.48 / 314.67 |
| FastAnvil PNG | 4 | 337.07 / 20.58 | 2584.50 / 305.78 |
| FastAnvil PNG | 5 | 345.54 / 21.88 | 2570.95 / 313.83 |
| Export | 1 | 276.47 / 13.54 | 860.44 / 240.42 |
| Export | 2 | 313.65 / 13.57 | 985.49 / 236.79 |
| Export | 3 | 253.49 / 13.54 | 851.05 / 225.16 |
| Export | 4 | 275.49 / 13.53 | 923.48 / 234.24 |
| Export | 5 | 257.60 / 13.53 | 906.14 / 228.12 |
| Million-chunk selection | 1 | 2126.87 / 13.46 | 8776.36 / 936.29 |
| Million-chunk selection | 2 | 2166.78 / 13.65 | 8838.91 / 941.80 |
| Million-chunk selection | 3 | 2104.99 / 15.15 | 8788.10 / 941.34 |
| Million-chunk selection | 4 | 2141.09 / 13.37 | 9162.04 / 937.10 |
| Million-chunk selection | 5 | 2244.77 / 15.15 | 8958.71 / 1184.51 |
| Four-million-chunk selection | 1 | 11181.35 / 15.61 | 58636.00 / 952.92 |
| Four-million-chunk selection | 2 | 16098.95 / 15.84 | 61507.00 / 944.32 |
| Four-million-chunk selection | 3 | 12781.51 / 15.66 | 61776.29 / 943.34 |
| Four-million-chunk selection | 4 | 16512.33 / 15.70 | 59990.21 / 745.32 |
| Four-million-chunk selection | 5 | 15234.95 / 15.36 | 61861.62 / 945.68 |
| Shuffled selection | 1 | 333.97 / 12.98 | 1703.68 / 698.20 |
| Shuffled selection | 2 | 360.39 / 12.97 | 1723.05 / 702.42 |
| Shuffled selection | 3 | 420.51 / 12.97 | 1659.16 / 705.20 |
| Shuffled selection | 4 | 347.57 / 14.51 | 1639.53 / 700.09 |
| Shuffled selection | 5 | 340.40 / 14.52 | 1620.84 / 701.05 |
| Shuffled PNG | 1 | 684.41 / 26.23 | 2853.60 / 707.39 |
| Shuffled PNG | 2 | 690.08 / 26.23 | 2848.97 / 700.25 |
| Shuffled PNG | 3 | 683.51 / 26.50 | 2853.05 / 680.20 |
| Shuffled PNG | 4 | 716.93 / 26.51 | 2883.03 / 683.65 |
| Shuffled PNG | 5 | 697.05 / 26.24 | 2996.65 / 674.02 |
| Timestamp | 1 | 155.62 / 14.71 | 923.62 / 573.19 |
| Timestamp | 2 | 158.60 / 13.61 | 950.48 / 568.07 |
| Timestamp | 3 | 159.28 / 13.61 | 922.91 / 568.60 |
| Timestamp | 4 | 160.91 / 13.60 | 940.50 / 567.47 |
| Timestamp | 5 | 163.45 / 12.38 | 962.58 / 570.92 |
| Script | 1 | 480.41 / 16.04 | 1494.93 / 431.09 |
| Script | 2 | 505.32 / 16.05 | 1521.92 / 434.32 |
| Script | 3 | 477.36 / 16.07 | 1508.13 / 489.20 |
| Script | 4 | 487.27 / 16.06 | 1508.75 / 440.80 |
| Script | 5 | 471.69 / 17.08 | 1576.98 / 437.80 |
| Smooth activity PNG | 1 | 767.51 / 26.19 | 2989.88 / 687.84 |
| Smooth activity PNG | 2 | 765.89 / 26.26 | 3172.42 / 698.59 |
| Smooth activity PNG | 3 | 775.21 / 26.54 | 3056.02 / 688.11 |
| Smooth activity PNG | 4 | 762.48 / 26.39 | 3162.73 / 710.57 |
| Smooth activity PNG | 5 | 774.23 / 26.54 | 2986.36 / 685.20 |
| Unpadded PNG | 1 | 198.38 / 21.04 | 1640.92 / 362.98 |
| Unpadded PNG | 2 | 172.62 / 20.98 | 1660.22 / 363.28 |
| Unpadded PNG | 3 | 187.47 / 20.99 | 1661.60 / 365.45 |
| Unpadded PNG | 4 | 194.37 / 20.96 | 1653.27 / 353.77 |
| Unpadded PNG | 5 | 197.11 / 21.05 | 1641.18 / 362.31 |
| Modern PNG | 1 | 417.64 / 22.59 | 2852.81 / 466.73 |
| Modern PNG | 2 | 415.88 / 26.35 | 2914.60 / 420.95 |
| Modern PNG | 3 | 417.93 / 22.50 | 3076.84 / 466.74 |
| Modern PNG | 4 | 423.04 / 22.59 | 2938.22 / 468.84 |
| Modern PNG | 5 | 416.90 / 23.10 | 3063.00 / 466.52 |

</details>

## Preview 13 development checks

### Desktop GPU memory

I compared two Windows builds of the ignored `gpu::tests::overlay_colors_and_alpha` test. The baseline was `1760386` with wgpu's performance allocation policy. The second used `MemoryHints::MemoryUsage`. Both used the same RTX 4090, tile data, number of workers and pixel checks. Each ran in a fresh process. After one warmup per build, ten timed pairs alternated order. The table shows medians and ranges. Windows peak working set includes host allocations and driver overhead. It does not measure dedicated video memory.

| Measurement | Default allocator | Smaller allocations |
|---|---:|---:|
| Process peak, MiB | 228.67 (228.39–229.18) | 109.33 (108.35–110.08) |
| 100 sequential blends, ms | 71.17 (69.68–73.54) | 71.34 (69.95–72.96) |
| 150 blends with three workers, ms | 53.51 (50.18–61.29) | 52.71 (50.40–58.66) |
| End-to-end process time, ms | 633.97 (598.68–695.99) | 640.60 (597.54–679.29) |

The smaller allocation policy saved about 119 MiB in this process. Timing ranges overlap. The separate exhaustive D3D12 comparison still matched the CPU implementation for all 16,777,216 channel combinations. To repeat the check in each checkout, run `cargo test --release --locked --lib gpu::tests::overlay_colors_and_alpha -- --ignored --exact --nocapture`. For the process measurement, run the resulting test executable directly with `--ignored --exact gpu::tests::overlay_colors_and_alpha --nocapture`, reading PeakWorkingSet64 at two-millisecond intervals. Exclude compilation.

### Desktop occupancy view

The new low-detail view reads occupied chunk positions from the region index. A fresh profile on the 4,194,304-chunk fixture reported all 4,096 masks ready at 335 ms with a peak working set of 81.31 MiB. This measures a different display mode from the preceding terrain benchmarks. Ctrl+0 reached the next GPUI callback in 1.92 ms and restored detailed terrain. On a separate generated sparse fixture, all 1,024 chunk centers in a desktop screenshot matched the source header, including the 316 occupied chunks and 708 gaps. A second session preserved the custom color and background.

## Windows preview 12

The packaged Windows x64 executables and benchmark script were built from `4d8672f`. Each workload used unmodified Java 2.9 and the extracted Rust CLI with one processing worker and four writers for file operations. A warmup preceded five timed pairs, alternating launch order. Medians include process startup and output. Peak working sets were sampled every 5 ms. Image runs used fresh application caches. The OS file cache was shared across runs and could evict portions of the 16 GiB fixture.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 355.65 | 1601.34 | 4.50× | 12.99 | 698.59 |
| Surface PNG, 16,384 generated chunks | 710.84 | 2856.65 | 4.02× | 26.41 | 677.35 |
| Surface PNG, 225 full 1.19.4 chunks | 365.84 | 2576.57 | 7.04× | 20.68 | 313.85 |
| Chunk export, 14,758 selected chunks | 263.17 | 908.47 | 3.45× | 13.54 | 235.46 |
| Selection, 1,048,576 generated chunks | 2105.29 | 8920.16 | 4.24× | 13.50 | 1181.59 |
| Selection, 4,194,304 generated chunks | 11423.55 | 62208.33 | 5.45× | 15.48 | 943.66 |
| Selection, 147,456 shuffled chunks | 347.33 | 1628.69 | 4.69× | 13.00 | 703.31 |
| Surface PNG, 16,384 shuffled chunks | 701.29 | 2817.71 | 4.02× | 26.57 | 677.91 |
| Set timestamps, 16,384 shuffled chunks | 161.83 | 989.90 | 6.12× | 13.62 | 570.68 |
| Increment InhabitedTime by script, 16,384 shuffled chunks | 491.00 | 1517.71 | 3.09× | 16.07 | 458.08 |
| Smooth activity PNG, 16,384 generated chunks | 773.61 | 3048.29 | 3.94× | 26.48 | 687.59 |

All 66 pairs including warmups agreed on the checked results. Selections matched by sorted CSV rows, including 419,428 rows in the largest result. The 144 exported files matched by relative path and SHA-256. Images matched by dimensions and decoded RGBA pixels. The new smooth activity case covers all 4,194,304 pixels in a 2,048 × 2,048 export, with InhabitedTime ranging from 0 to 12,000 ticks. The CLI uses smooth overlays by default. The earlier wide-image development comparison below used the per-chunk style.

For the two changes, fresh copies of identical shuffled regions were prepared before timing. Java modified its disposable copy in place. Rust produced a separate world. An independent reader checked every timestamp and typed NBT tree against the intended change, level.dat, and the untouched Rust input. The timestamp operation preserved Rust's original compressed records. Generated chunks have one section each. Launch time is especially significant for the small real-world image. These are measurements of specific CLI tasks on this machine.

To reproduce the new image comparison use the same four-by-four generated terrain world, full selection and JavaFX modules as the surface comparison. The edit commands generate their own inputs. See the preceding preview's change setup for dependencies.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -World $world -ImageSelection $selection -JavaFxModulePath $mods -ActivityOverlay -Threads 1
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -ChangeFixture Timestamp -Side 4 -Threads 1 -WriteThreads 4
./scripts/benchmark.ps1 -Rust $rust -Jar $jar -ChangeFixture Script -Side 4 -Threads 1 -WriteThreads 4
```

### Desktop and validation

On a separate fresh profile, the extracted Windows desktop indexed the 4,194,304 generated chunks in 411 ms using 32 workers. The first terrain was ready at 539 ms, with all 4,096 tiles ready at 4.38 s and no failures. Peak working set through readiness was 129.43 MiB. The 95th percentile interval between GPUI render callbacks was 45.92 ms and the longest was 126.52 ms. A drag selected 4,064,256 chunks. Ctrl+0 preserved that count and reached the next callback in 2.04 ms, excluding subsequent tile loading and screen presentation. This single desktop check is separate from the paired CLI runs.

The release build passed 132 desktop-feature tests and 96 in the overlapping CLI-only suite. Two GPU tests and three Java clipboard checks passed separately. The smooth overlay was saved and restored after a desktop restart. Six extra image comparisons against Java matched all 6,162,432 decoded RGBA pixels. Independent validation also covered filters, three-layer edits, tag types, lighting and legacy saves. The documented Java 2.9 xPos, uniform-palette and custom-height discrepancies remain outside these timed tasks.

<details>
<summary>Paired measurements in milliseconds and MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 432.88 / 12.98 | 1669.48 / 699.76 |
| Selection | 2 | 355.35 / 13.00 | 1590.60 / 692.23 |
| Selection | 3 | 347.41 / 12.99 | 1626.99 / 704.84 |
| Selection | 4 | 355.65 / 13.00 | 1601.34 / 693.80 |
| Selection | 5 | 357.49 / 12.99 | 1585.93 / 698.59 |
| Generated PNG | 1 | 757.01 / 26.21 | 2858.35 / 682.86 |
| Generated PNG | 2 | 705.14 / 26.57 | 2813.82 / 674.35 |
| Generated PNG | 3 | 737.26 / 26.26 | 2892.27 / 707.75 |
| Generated PNG | 4 | 710.84 / 26.41 | 2856.65 / 677.35 |
| Generated PNG | 5 | 698.77 / 26.44 | 2825.40 / 669.67 |
| FastAnvil PNG | 1 | 394.52 / 20.61 | 2575.02 / 314.38 |
| FastAnvil PNG | 2 | 365.84 / 20.71 | 2597.41 / 314.39 |
| FastAnvil PNG | 3 | 335.39 / 22.16 | 2576.57 / 313.85 |
| FastAnvil PNG | 4 | 331.89 / 20.67 | 2576.06 / 313.82 |
| FastAnvil PNG | 5 | 367.54 / 20.68 | 2634.34 / 305.22 |
| Export | 1 | 280.82 / 13.52 | 983.63 / 233.82 |
| Export | 2 | 263.17 / 13.54 | 873.09 / 235.46 |
| Export | 3 | 246.29 / 13.55 | 908.47 / 241.39 |
| Export | 4 | 279.12 / 13.55 | 882.50 / 231.77 |
| Export | 5 | 244.18 / 13.53 | 932.94 / 237.47 |
| Million-chunk selection | 1 | 2094.39 / 13.39 | 9064.16 / 1182.90 |
| Million-chunk selection | 2 | 2062.21 / 15.07 | 8920.16 / 937.91 |
| Million-chunk selection | 3 | 2105.29 / 13.50 | 8808.89 / 1183.69 |
| Million-chunk selection | 4 | 2320.52 / 15.05 | 8679.86 / 1181.59 |
| Million-chunk selection | 5 | 2162.84 / 13.46 | 9249.71 / 944.57 |
| Four-million-chunk selection | 1 | 11164.62 / 15.48 | 57590.75 / 948.96 |
| Four-million-chunk selection | 2 | 12414.82 / 17.07 | 60511.86 / 949.48 |
| Four-million-chunk selection | 3 | 11161.85 / 15.73 | 62208.33 / 941.74 |
| Four-million-chunk selection | 4 | 11778.39 / 15.46 | 62287.42 / 943.66 |
| Four-million-chunk selection | 5 | 11423.55 / 15.46 | 63279.24 / 736.73 |
| Shuffled selection | 1 | 341.80 / 13.00 | 1596.09 / 697.01 |
| Shuffled selection | 2 | 372.38 / 13.02 | 1917.26 / 706.25 |
| Shuffled selection | 3 | 361.45 / 13.00 | 1748.69 / 703.31 |
| Shuffled selection | 4 | 347.33 / 12.99 | 1628.69 / 706.94 |
| Shuffled selection | 5 | 335.80 / 13.00 | 1578.08 / 696.81 |
| Shuffled PNG | 1 | 714.58 / 26.59 | 2799.27 / 682.36 |
| Shuffled PNG | 2 | 710.43 / 26.32 | 2817.71 / 677.39 |
| Shuffled PNG | 3 | 701.29 / 26.31 | 2855.25 / 675.15 |
| Shuffled PNG | 4 | 690.56 / 26.68 | 2791.19 / 680.18 |
| Shuffled PNG | 5 | 698.26 / 26.57 | 2851.52 / 677.91 |
| Timestamp | 1 | 161.83 / 13.64 | 989.90 / 566.10 |
| Timestamp | 2 | 233.85 / 13.62 | 991.98 / 572.77 |
| Timestamp | 3 | 212.85 / 13.61 | 980.36 / 570.68 |
| Timestamp | 4 | 158.41 / 13.62 | 1140.52 / 579.76 |
| Timestamp | 5 | 161.67 / 13.62 | 979.31 / 566.91 |
| Script | 1 | 493.94 / 16.07 | 1504.60 / 438.40 |
| Script | 2 | 618.99 / 16.07 | 1556.59 / 510.29 |
| Script | 3 | 482.06 / 16.07 | 1517.71 / 458.08 |
| Script | 4 | 472.03 / 16.10 | 1502.13 / 437.07 |
| Script | 5 | 491.00 / 16.06 | 1552.45 / 463.96 |
| Smooth activity PNG | 1 | 762.44 / 26.62 | 2988.93 / 685.44 |
| Smooth activity PNG | 2 | 760.36 / 26.37 | 3179.03 / 705.32 |
| Smooth activity PNG | 3 | 799.08 / 26.29 | 3033.89 / 687.59 |
| Smooth activity PNG | 4 | 773.61 / 26.48 | 3048.29 / 682.98 |
| Smooth activity PNG | 5 | 786.25 / 26.49 | 3392.52 / 694.79 |

</details>

## Preview 12 development checks

### Wide image export

Two Windows release builds of the Rust CLI exported the same 32,768 × 512 row from the 4,194,304-chunk generated world. Each launch had a fresh SQLite cache and four processing threads. We alternated order and compared PNG bytes for one warmup and five timed pairs per task. All 36 files matched the expected SHA-256 for their task. Values are the medians of the five timed runs. Peak working set was sampled every 5 ms. The GPU was an RTX 4090.

| Image | Before, ms | After, ms | Before, MiB | After, MiB |
|---|---:|---:|---:|---:|
| Terrain | 503.88 | 479.19 | 57.69 | 57.54 |
| InhabitedTime | 1,172.88 | 535.28 | 271.47 | 58.43 |
| Path reading region/InhabitedTime | 1,237.51 | 535.30 | 270.59 | 59.02 |

The initial build was `76cf272`. It read each overlay four times to produce four strips. The final build was `a9173d1`. It renders each region once, buffers compressed parts of the same region row, and applies the tint in CPU memory for file exports. The desktop still uses wgpu for full-detail overlay tiles. The CPU blend matched both the earlier formula and the D3D12 shader on this GPU across all 16,777,216 byte triples of terrain, tint and alpha. Timing includes process and graphics startup. The small terrain-only improvement falls within the spread of individual runs.

To repeat, build each commit with `cargo build --release --locked` and save each executable under a separate path. Generate a disposable input with `-m fixture --side 64` if the scaling fixture is unavailable. Allow 17 GiB for the input. In PowerShell 7 run `./scripts/benchmark_wide.ps1 -Before $before -After $after -Fixture $fixture -Results $newFolder`. The output folder retains all PNGs, caches and timings.

### Desktop cancellation on Windows

On a generated 16 GiB world, pressing Esc after at least 1,071 of 4,096 region files had been prepared cancelled a field change. Closing the window while saving a 32,768 × 32,768 PNG and choosing **Cancel save** stopped a second operation after at least 4,096 image rows. Both tests retained the 4,194,304-chunk selection. No output or staging file remained. Source sizes and modification times agreed for all 4,097 files and the SHA-256 of region (0, 0) also matched. A separate test on a one-region fixture verified that the native close dialog preserved or discarded an unsaved NBT change as requested. Source file hashes matched after closing.

## Windows preview 11

The packaged Windows x64 binaries were built from `5c29622`. The edit benchmark extension is in `3934b81`. Each comparison uses unmodified Java 2.9 and the extracted CLI, one processing worker and four writers for file operations. After a warmup, five timed pairs alternated launch order. The table reports medians of process wall time and peak working set, including startup and output. Peak working set was sampled at 5 ms intervals. Each image had a fresh application cache. The OS file cache was not reset between processes. In particular, the 16 GiB fixture need not stay in memory.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 354.08 | 1614.31 | 4.56× | 12.91 | 699.88 |
| Surface PNG, 16,384 generated chunks | 705.83 | 2883.00 | 4.08× | 26.27 | 700.49 |
| Surface PNG, 225 full 1.19.4 chunks | 338.85 | 2493.11 | 7.36× | 20.59 | 312.94 |
| Chunk export, 14,758 selected chunks | 264.46 | 999.82 | 3.78× | 13.46 | 240.90 |
| Selection, 1,048,576 generated chunks | 2119.95 | 8939.78 | 4.22× | 13.32 | 1183.23 |
| Selection, 4,194,304 generated chunks | 15925.21 | 62808.28 | 3.94× | 15.37 | 943.25 |
| Selection, 147,456 shuffled chunks | 368.32 | 1614.18 | 4.38× | 12.94 | 701.27 |
| Surface PNG, 16,384 shuffled chunks | 687.71 | 2811.33 | 4.09× | 26.19 | 683.89 |
| Set timestamps, 16,384 shuffled chunks | 170.87 | 943.86 | 5.52× | 13.54 | 566.19 |
| Increment InhabitedTime by script, 16,384 shuffled chunks | 493.37 | 1523.82 | 3.09× | 16.00 | 449.19 |

All 60 pairs including warmups agreed on their checked outputs. Selections had identical sorted CSV rows, including the 419,428-row result on the largest generated world. Every PNG had the same dimensions and decoded RGBA pixels. All 144 exported files matched by path and SHA-256. The small FastAnvil image includes substantial launch time. Generated worlds have one section per chunk. These measurements describe the listed CLI workloads on this machine.

### Change benchmarks

Both editors started with identical new copies of a generated 16-region fixture with shuffled sectors. Initial copying and independent verification were outside the timer. Java edits its temporary copy in place. Rust writes a new world and leaves its input unchanged. One task sets every timestamp to 1710000000. The other runs the same standalone script, adding one tick to each InhabitedTime. An independent nbtlib reader compared every timestamp and typed NBT tree against the expected edit. It also checked level.dat and the Rust input files. The Rust timestamp operation retained the original compressed bytes.

With Python, nbtlib and NumPy available, run the following in PowerShell 7. These modes generate their own files and do not accept a world path.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
./scripts/benchmark.ps1 -Jar $jar -Rust $rust -ChangeFixture Timestamp -Side 4 -Threads 1 -WriteThreads 4
./scripts/benchmark.ps1 -Jar $jar -Rust $rust -ChangeFixture Script -Side 4 -Threads 1 -WriteThreads 4
```

### Desktop and validation

In one run of the extracted desktop application on 4,194,304 chunks, indexing ended at 348 ms using 32 workers, first terrain appeared at 448 ms, and all 4,096 tiles were ready at 4.57 s. There were zero failed tiles. Peak working set through readiness was 126.42 MiB. A rectangular selection of 691,200 chunks in the distant overview retained its boundaries through Ctrl+0 and Fit. Those actions took 2.17 ms and 4.34 ms to reach the next GPUI callback. This excludes subsequent tile loading and screen presentation. Other correctness checks were running during this desktop test.

The release build passed 115 desktop-feature tests and 80 in the overlapping CLI-only suite. The GPU test and Windows Java clipboard tests passed separately. Independent checks included the same three-layer script on Java and Rust, 27 lighting cases, 21 translation catalogs and reports, and 26 expected filter selections. The documented Java 2.9 xPos, uniform-palette and custom-height discrepancies remain outside the timed tasks.

<details>
<summary>Paired measurements in milliseconds and MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 346.19 / 12.92 | 1644.77 / 703.18 |
| Selection | 2 | 355.79 / 12.91 | 1634.01 / 699.88 |
| Selection | 3 | 348.15 / 12.93 | 1598.59 / 697.63 |
| Selection | 4 | 354.08 / 12.89 | 1614.31 / 709.85 |
| Selection | 5 | 355.36 / 12.89 | 1578.58 / 694.91 |
| Generated PNG | 1 | 711.53 / 26.27 | 2852.40 / 675.78 |
| Generated PNG | 2 | 705.83 / 26.43 | 2823.13 / 684.45 |
| Generated PNG | 3 | 706.79 / 26.52 | 2883.00 / 700.49 |
| Generated PNG | 4 | 703.02 / 26.17 | 2965.45 / 706.36 |
| Generated PNG | 5 | 689.10 / 26.16 | 3187.41 / 704.99 |
| FastAnvil PNG | 1 | 336.96 / 20.55 | 2530.58 / 314.47 |
| FastAnvil PNG | 2 | 374.47 / 20.55 | 2492.77 / 312.94 |
| FastAnvil PNG | 3 | 338.85 / 20.96 | 2493.11 / 312.76 |
| FastAnvil PNG | 4 | 335.82 / 21.96 | 2575.56 / 297.29 |
| FastAnvil PNG | 5 | 349.64 / 20.59 | 2484.16 / 314.63 |
| Export | 1 | 255.19 / 13.46 | 912.96 / 240.90 |
| Export | 2 | 264.46 / 13.45 | 1044.47 / 246.77 |
| Export | 3 | 487.77 / 13.47 | 1097.11 / 231.52 |
| Export | 4 | 293.37 / 13.45 | 999.82 / 232.23 |
| Export | 5 | 263.74 / 13.49 | 958.62 / 244.17 |
| Million-chunk selection | 1 | 2119.95 / 13.52 | 8939.78 / 1183.23 |
| Million-chunk selection | 2 | 2093.54 / 13.37 | 8943.00 / 1184.88 |
| Million-chunk selection | 3 | 2105.53 / 13.32 | 8839.03 / 1183.28 |
| Million-chunk selection | 4 | 2165.40 / 13.31 | 9261.93 / 936.31 |
| Million-chunk selection | 5 | 2162.13 / 13.30 | 8741.85 / 942.15 |
| Four-million-chunk selection | 1 | 16155.72 / 15.41 | 60963.82 / 738.21 |
| Four-million-chunk selection | 2 | 15925.21 / 15.36 | 59775.66 / 943.31 |
| Four-million-chunk selection | 3 | 16428.54 / 15.36 | 62808.28 / 943.25 |
| Four-million-chunk selection | 4 | 13223.17 / 15.48 | 65461.50 / 739.23 |
| Four-million-chunk selection | 5 | 12697.13 / 15.37 | 65197.34 / 944.93 |
| Shuffled selection | 1 | 353.57 / 12.94 | 1567.85 / 703.55 |
| Shuffled selection | 2 | 368.32 / 12.94 | 1614.18 / 701.27 |
| Shuffled selection | 3 | 348.97 / 12.94 | 1578.90 / 695.52 |
| Shuffled selection | 4 | 387.77 / 12.93 | 1627.51 / 705.19 |
| Shuffled selection | 5 | 376.47 / 12.93 | 1635.76 / 693.91 |
| Shuffled PNG | 1 | 687.71 / 26.42 | 2803.71 / 682.19 |
| Shuffled PNG | 2 | 690.54 / 26.08 | 2796.17 / 683.89 |
| Shuffled PNG | 3 | 722.75 / 26.43 | 2827.07 / 673.36 |
| Shuffled PNG | 4 | 685.51 / 26.19 | 2824.22 / 692.86 |
| Shuffled PNG | 5 | 682.92 / 26.13 | 2811.33 / 686.94 |
| Timestamp | 1 | 200.53 / 13.54 | 965.39 / 570.61 |
| Timestamp | 2 | 166.52 / 13.54 | 976.84 / 566.19 |
| Timestamp | 3 | 161.38 / 13.54 | 943.86 / 569.71 |
| Timestamp | 4 | 180.64 / 13.53 | 938.32 / 564.59 |
| Timestamp | 5 | 170.87 / 13.54 | 938.78 / 562.88 |
| Script | 1 | 493.37 / 15.99 | 1524.20 / 431.41 |
| Script | 2 | 501.23 / 16.00 | 1551.07 / 459.61 |
| Script | 3 | 460.29 / 15.99 | 1485.71 / 449.19 |
| Script | 4 | 485.79 / 16.00 | 1523.82 / 448.42 |
| Script | 5 | 517.87 / 16.00 | 1476.35 / 482.93 |

</details>

## Preview 11 development checks

The edit benchmark compares the Rust writer in `33836c0` against the same writer reading from the original region in sector order. Both are Windows release builds without desktop features. The source was the same generated 144-region Shuffled fixture described below, with 147,456 ZLIB chunks. Each process wrote a fresh full copy with one processing worker and four writer threads. One warmup pair preceded five timed pairs with alternating launch order. This is a comparison between Rust builds.

| Change | Before, ms | After, ms | Median ratio |
|---|---:|---:|---:|
| Set every timestamp | 2733.58 | 350.53 | 7.80× |
| Run a script on every chunk, edit one | 3862.87 | 897.81 | 4.30× |

The timestamp pairs in milliseconds were 3018.55 / 531.32, 2724.89 / 388.05, 2733.58 / 339.00, 2736.12 / 350.53 and 2711.28 / 343.99. The script pairs were 3901.10 / 897.81, 3931.45 / 885.02, 3805.68 / 923.69, 3862.87 / 977.58 and 3844.36 / 890.22.

All 24 copies passed checks for record locations by logical slot, timestamps, unchanged compressed payloads and the scripted chunk's full typed NBT. Validation and temporary-directory cleanup ran outside each timed interval. The benchmark targets physically fragmented regions. Results depend on storage, file cache residency, compression and script cost.

Build both commits with `cargo build --release --locked --no-default-features`, retaining a separate executable for each. Generate and shuffle the Bench fixture as described below. With NumPy and nbtlib installed, run `python scripts/benchmark_edits.py BEFORE_EXE AFTER_EXE Shuffled`.

### Distant overview

A CPU-only experiment built a synthetic index of 65,536 full regions with every tenth region selected. The 1,008 × 724 viewport moved one chunk per sample, forcing 51 coverage redraws. A separate 10,000 repeated lookups used a fixed camera. The initial rasterizer took 4.750 ms at the median and 4.892 ms at the 95th percentile. Walking the ordered world and selection indexes together and skipping unnecessary mask counts reduced those figures to 2.469 ms and 2.589 ms. The unchanged-frame cache returned an image reference in about 9 ns on average. This excludes world indexing, GPUI painting, texture upload and presentation. Run `cargo test --locked --release --bin mca-selector coverage_cost -- --ignored --nocapture` to repeat the current implementation.

A separate Windows desktop test used two generated chunks in regions (-58,000, -30,000) and (58,000, 30,000). Fit initially showed neither chunk. After the zoom and coverage changes, both appeared, clicking one selected it, dragging across both selected the pair, and Undo restored the single selection. Hovering the southeast marker and pressing Ctrl+0 centered the terrain at chunk (1,856,016, 960,016). Fit retained the selection.

## Windows preview 10

The published x64 executables were built from `0038f26`. The table shows medians over five timed process pairs after a warmup pair. Launch order alternated. The Rust CLI and unmodified Java 2.9 used the same inputs on this PC, one processing worker and four file writers for chunk export. Times include startup and writing output. Peak working set was sampled at 5 ms intervals. Each image used a fresh application cache. Windows managed the filesystem cache, including the 16 GiB world.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 373.82 | 1600.50 | 4.28× | 12.98 | 701.49 |
| Surface PNG, 16,384 generated chunks | 719.30 | 2828.29 | 3.93× | 26.40 | 677.95 |
| Surface PNG, 225 full 1.19.4 chunks | 352.80 | 2548.87 | 7.22× | 20.63 | 310.90 |
| Chunk export, 14,758 selected chunks | 255.00 | 876.69 | 3.44× | 13.54 | 237.99 |
| Selection, 1,048,576 generated chunks | 2120.70 | 8860.30 | 4.18× | 13.37 | 1184.67 |
| Selection, 4,194,304 generated chunks | 16146.26 | 62944.92 | 3.90× | 15.47 | 943.87 |
| Selection, 147,456 shuffled chunks | 351.20 | 1592.93 | 4.54× | 12.98 | 700.47 |
| Surface PNG, 16,384 shuffled chunks | 707.98 | 2886.94 | 4.08× | 26.39 | 686.88 |

All 48 pairs agreed on sorted selection rows, image dimensions and decoded pixels, or the names and SHA-256 hashes of all 144 exported files. The four-million-chunk selection produced 419,428 rows. The generated terrain has one section per chunk. The small 1.19.4 image includes substantial startup time. These comparisons measure the listed CLI tasks only.

### Desktop observations

On one run of the extracted desktop build, the 4,096-region world indexed in 377 ms using 32 workers. The first terrain appeared at 481 ms. All 4,096 tiles were ready at 4.51 s with zero failed tiles. Peak working set through readiness was 124.52 MiB. Other correctness checks were running during this desktop test.

Zooming from the overview to 100% took 2.10 ms to the next GPUI callback. The visual filter for `InhabitedTime < 1200` selected 419,428 chunks. Undo cleared the selection and redo restored it. Fitting the selection back on screen took 8.77 ms to the next callback. Those two timings measure event handling through the next callback. They exclude subsequent tile loads and monitor scanout.

### Validation

The release build passed 104 tests with desktop features and 74 in the overlapping CLI-only suite. The packaged CLI passed the independent filter and lighting checks (26 expected selection sets and 27 lighting cases), alongside the Anvil, script and coordinate checks described below. Java 2.9 skipped the first region column for one xPos boundary case. The Rust result agreed with the generated coordinates. These checks are outside the timed comparisons.

<details>
<summary>Five measured pairs per workload, elapsed milliseconds and peak working set in MiB</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 353.24 / 14.50 | 1600.50 / 705.02 |
| Selection | 2 | 355.00 / 12.96 | 1662.30 / 702.81 |
| Selection | 3 | 383.74 / 12.98 | 1595.39 / 699.56 |
| Selection | 4 | 373.82 / 12.97 | 1566.02 / 701.32 |
| Selection | 5 | 374.54 / 13.00 | 1637.50 / 701.49 |
| Generated PNG | 1 | 719.30 / 26.30 | 2807.61 / 676.46 |
| Generated PNG | 2 | 705.24 / 26.55 | 2901.84 / 676.29 |
| Generated PNG | 3 | 730.58 / 26.55 | 2835.10 / 677.95 |
| Generated PNG | 4 | 698.47 / 26.40 | 2828.29 / 679.68 |
| Generated PNG | 5 | 724.63 / 26.16 | 2812.72 / 706.55 |
| FastAnvil PNG | 1 | 348.65 / 20.62 | 2589.05 / 298.20 |
| FastAnvil PNG | 2 | 382.63 / 20.71 | 2578.51 / 294.54 |
| FastAnvil PNG | 3 | 352.80 / 20.62 | 2508.99 / 313.05 |
| FastAnvil PNG | 4 | 352.37 / 22.17 | 2548.87 / 310.90 |
| FastAnvil PNG | 5 | 357.83 / 20.63 | 2530.05 / 314.75 |
| Export | 1 | 270.85 / 13.54 | 905.81 / 235.38 |
| Export | 2 | 255.00 / 13.55 | 821.21 / 237.99 |
| Export | 3 | 249.61 / 13.54 | 917.97 / 244.71 |
| Export | 4 | 254.08 / 13.52 | 870.54 / 248.04 |
| Export | 5 | 288.45 / 13.53 | 876.69 / 231.41 |
| Million-chunk selection | 1 | 2120.20 / 13.36 | 8820.17 / 1185.00 |
| Million-chunk selection | 2 | 2154.66 / 13.45 | 8860.30 / 1185.52 |
| Million-chunk selection | 3 | 2111.01 / 13.34 | 9255.32 / 936.20 |
| Million-chunk selection | 4 | 2333.97 / 13.44 | 8903.60 / 948.67 |
| Million-chunk selection | 5 | 2120.70 / 13.37 | 8777.37 / 1184.67 |
| Four-million-chunk selection | 1 | 15723.04 / 15.41 | 62944.92 / 952.73 |
| Four-million-chunk selection | 2 | 16571.18 / 15.41 | 63316.53 / 746.87 |
| Four-million-chunk selection | 3 | 16664.19 / 15.52 | 59798.53 / 953.07 |
| Four-million-chunk selection | 4 | 16073.22 / 15.47 | 61549.14 / 739.46 |
| Four-million-chunk selection | 5 | 16146.26 / 15.51 | 64147.05 / 943.87 |
| Shuffled selection | 1 | 344.98 / 12.99 | 1572.05 / 694.64 |
| Shuffled selection | 2 | 352.51 / 12.96 | 1608.34 / 699.35 |
| Shuffled selection | 3 | 351.20 / 12.96 | 1576.86 / 703.28 |
| Shuffled selection | 4 | 340.23 / 12.98 | 1592.93 / 700.47 |
| Shuffled selection | 5 | 380.21 / 13.00 | 1606.21 / 703.02 |
| Shuffled PNG | 1 | 709.94 / 26.38 | 2792.64 / 682.28 |
| Shuffled PNG | 2 | 707.98 / 26.42 | 2886.94 / 686.88 |
| Shuffled PNG | 3 | 708.76 / 26.38 | 2861.22 / 703.81 |
| Shuffled PNG | 4 | 706.19 / 26.39 | 2938.05 / 681.38 |
| Shuffled PNG | 5 | 703.62 / 26.56 | 3036.64 / 705.47 |

</details>

## Preview 10 development checks

The first Windows x64 candidate at `a900196` ran against the unmodified 2.9 JAR. Both programs used the same files, one processing worker, four file writers for export and a fresh process for each run. One untimed pair preceded five timed pairs with alternating launch order. The table shows process medians including startup and output. Peak working set is sampled every 5 ms. Each PNG run has a new application cache. Windows controls its own file cache. The 16 GiB corpus need not remain resident between passes.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 377.98 | 1681.01 | 4.45× | 12.94 | 701.50 |
| Surface PNG, 16,384 generated chunks | 713.72 | 2896.68 | 4.06× | 26.37 | 678.75 |
| Surface PNG, 225 full 1.19.4 chunks | 374.25 | 2537.67 | 6.78× | 21.88 | 311.52 |
| Chunk export, 14,758 selected chunks | 253.78 | 872.57 | 3.44× | 13.48 | 240.93 |
| Selection, 1,048,576 generated chunks | 2124.58 | 9196.88 | 4.33× | 13.35 | 938.93 |
| Selection, 4,194,304 generated chunks | 16387.40 | 62286.50 | 3.80× | 15.43 | 943.13 |
| Selection, 147,456 shuffled chunks | 362.95 | 1643.44 | 4.53× | 12.96 | 701.41 |
| Surface PNG, 16,384 shuffled chunks | 693.58 | 2862.04 | 4.13× | 26.39 | 675.59 |

All 48 pairs including warmups agreed on sorted CSV rows, decoded RGBA plus image dimensions, or paths and hashes of all 144 exported files. The small FastAnvil image includes substantial launch time. The 4,194,304-chunk world consists of simple one-section chunks. Fragmented workloads use the same deterministic sector shuffle described below. The first candidate predates the lighting, script and renderer fixes. The timed selection uses `InhabitedTime < 1200`, and does not exercise those features.

<details>
<summary>All 40 timed pairs for the first candidate</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 384.80 / 12.93 | 1806.16 / 703.33 |
| Selection | 2 | 377.98 / 12.95 | 1653.55 / 696.29 |
| Selection | 3 | 370.17 / 12.94 | 1695.19 / 702.92 |
| Selection | 4 | 382.81 / 12.96 | 1681.01 / 701.50 |
| Selection | 5 | 350.56 / 12.94 | 1642.78 / 693.32 |
| Generated PNG | 1 | 708.67 / 26.38 | 2918.04 / 675.55 |
| Generated PNG | 2 | 713.72 / 26.18 | 2848.51 / 678.75 |
| Generated PNG | 3 | 704.10 / 26.24 | 2896.68 / 710.50 |
| Generated PNG | 4 | 734.83 / 26.37 | 2924.90 / 677.36 |
| Generated PNG | 5 | 714.40 / 26.52 | 2861.20 / 706.82 |
| FastAnvil PNG | 1 | 343.90 / 20.79 | 2568.96 / 315.04 |
| FastAnvil PNG | 2 | 450.62 / 22.09 | 2510.69 / 292.67 |
| FastAnvil PNG | 3 | 342.62 / 22.01 | 2537.67 / 311.00 |
| FastAnvil PNG | 4 | 374.25 / 20.57 | 2531.21 / 311.52 |
| FastAnvil PNG | 5 | 375.84 / 21.88 | 2682.11 / 313.74 |
| Export | 1 | 248.02 / 13.48 | 872.57 / 242.90 |
| Export | 2 | 445.19 / 13.51 | 862.59 / 240.93 |
| Export | 3 | 251.80 / 13.48 | 921.69 / 226.20 |
| Export | 4 | 253.78 / 13.50 | 941.48 / 245.41 |
| Export | 5 | 323.82 / 13.47 | 864.20 / 223.46 |
| Million-chunk selection | 1 | 2096.89 / 13.35 | 8785.40 / 935.80 |
| Million-chunk selection | 2 | 2242.65 / 13.30 | 9215.10 / 936.77 |
| Million-chunk selection | 3 | 2124.58 / 15.09 | 9122.11 / 938.93 |
| Million-chunk selection | 4 | 2121.06 / 13.32 | 9196.88 / 939.79 |
| Million-chunk selection | 5 | 2140.79 / 13.42 | 9748.54 / 941.90 |
| Four-million-chunk selection | 1 | 16387.40 / 17.03 | 65155.41 / 950.80 |
| Four-million-chunk selection | 2 | 16802.38 / 15.41 | 61338.08 / 950.35 |
| Four-million-chunk selection | 3 | 16379.17 / 15.41 | 62286.50 / 941.67 |
| Four-million-chunk selection | 4 | 16995.42 / 15.43 | 61300.86 / 744.73 |
| Four-million-chunk selection | 5 | 16218.56 / 15.49 | 62782.55 / 943.13 |
| Shuffled selection | 1 | 360.37 / 12.96 | 1580.81 / 696.14 |
| Shuffled selection | 2 | 379.86 / 12.97 | 1674.99 / 702.39 |
| Shuffled selection | 3 | 362.95 / 12.96 | 1628.39 / 701.41 |
| Shuffled selection | 4 | 369.60 / 12.98 | 1967.43 / 697.78 |
| Shuffled selection | 5 | 350.93 / 12.96 | 1643.44 / 703.33 |
| Shuffled PNG | 1 | 699.40 / 26.25 | 2892.14 / 675.59 |
| Shuffled PNG | 2 | 693.58 / 26.53 | 2862.04 / 677.92 |
| Shuffled PNG | 3 | 693.52 / 26.27 | 2896.85 / 674.58 |
| Shuffled PNG | 4 | 699.54 / 26.60 | 2829.80 / 676.40 |
| Shuffled PNG | 5 | 693.54 / 26.39 | 2848.87 / 675.44 |

</details>

### Comparing Rust builds on the same machine

Preview 8 finished the largest selection in 11.57 s in an earlier session. To check for a regression, I repeated it back to back with the updated Rust CLI (`181e80b`). In five alternating pairs after a warmup the medians were 16.49 s for preview 8 and 16.28 s for the updated CLI. CPU medians were 10.77 and 10.44 s respectively. The elapsed ranges overlap. This comparison did not reproduce the earlier gap between builds. Peak working sets were 15.65 and 15.52 MiB. All 12 outputs matched SHA-256 `6747917fb3d59f33425493d8ae86c45cb3c9c1408e3c0b77339db62cda559f22`.

| Pair | Preview 8 ms | Updated ms | Preview 8 CPU ms | Updated CPU ms |
|---|---:|---:|---:|---:|
| 1 | 16493.62 | 16280.77 | 10687.50 | 10265.62 |
| 2 | 15461.75 | 16128.81 | 10765.62 | 10390.62 |
| 3 | 16929.66 | 17130.76 | 10578.12 | 10437.50 |
| 4 | 15346.20 | 16234.18 | 11062.50 | 10468.75 |
| 5 | 16523.50 | 16335.10 | 11015.62 | 10687.50 |

The next change decodes read-only chunks directly from the buffered file when the whole record is available. This avoids copying the padded record into an intermediate vector. On the 1,048,576-chunk fixture the median elapsed time across nine alternating pairs went from 2,107.74 to 2,095.11 ms, and median CPU time from 2,046.88 to 2,015.62 ms. Timings overlap, so this does not establish a speedup. The unit test checks that a complete buffered record needs no scratch allocation, even at 63 sectors. It also checks the copying fallback for records crossing a window or too large to fit. All 20 CSVs including warmups matched SHA-256 `d55963831a579491fdfc1a5a610306159638755d5d3f8bd300c957a81c7c8ac9`.

## Storage order on fragmented Anvil files

Anvil’s location table maps each logical chunk to sectors in its region file. After a save has been edited many times, adjacent slots can point far apart. Reading in slot order can repeatedly discard most of the 256 KiB buffer. The reader now retains the ordered slots from its existing overlap check. Queries, overlay reads, structure scans and the streaming renderer use that order. A detached scan list costs at most 2 KiB per reader. Output coordinates and the first logical slot used for color mapping stay unchanged.

To isolate this effect I compared the Rust Windows x64 release CLI at `c6eece9` with the scan change at `e217969` and the render change at `fbb1937`. I used the same machine, one worker, fresh processes, warm OS cache, separate empty SQLite caches for each PNG, one warmup and five alternating measured pairs. Times include launch and writing each new output. The shuffled copies deliberately model severe fragmentation with uniform one-sector chunks. Actual saves vary in record size, sparsity and fragmentation.

| Task | Layout | Before median ms | After median ms | Before / after |
|---|---|---:|---:|---:|
| Select 14,758 of 147,456 chunks | Sequential | 340.82 | 352.89 | 0.97× |
| Same selection | Shuffled | 2729.12 | 365.52 | 7.47× |
| Repeat selection, 15 measured pairs | Sequential | 337.18 | 337.02 | 1.00× |
| Render 16,384 chunks at 2,048 × 2,048 | Sequential | 672.46 | 673.43 | 1.00× |
| Same render | Shuffled | 974.28 | 674.24 | 1.44× |

All CSV files had SHA-256 `a730e29889ea878612dde04149b74edbd71b0626be7f793f3daa70a3577d1c26`. All PNGs had SHA-256 `4b0e571afa96540bd51b0912f5b080ba7c138c7e3e5017ac151c15e3192c04ef`. The follow-up on sequential data checked whether the small initial difference persisted. Its ranges overlap.

```powershell
& $rust -m fixture --side 12 -o Bench
& $rust -m fixture --side 4 --terrain -o Isles
python scripts/shuffle_fixture.py Bench Shuffled
python scripts/shuffle_fixture.py Isles ShuffledIsles
& $rust -m select -w Shuffled --process-threads 1 -q "InhabitedTime < 1200" -o hits.csv
-2..1 | ForEach-Object { $x=$_; -2..1 | ForEach-Object { "$x;$_" } } | Set-Content -Encoding utf8 whole.csv
& $rust -m image -w ShuffledIsles --process-threads 1 -s whole.csv -o shuffled.png
```

The fixture script writes only into a new directory. It reads every output file back and compares all timestamps and physical sector contents by logical slot. For the sequential comparison use the same commands with the original generated folders. Give each invocation a fresh output path.

<details>
<summary>Elapsed milliseconds in measurement order, warmups excluded</summary>

- Selection · Bench · before · 340.82, 332.04, 347.89, 346.31, 332.08
- Selection · Bench · after · 354.35, 337.62, 410.90, 352.89, 340.10
- Selection · Shuffled · before · 2787.14, 2735.55, 2717.38, 2717.19, 2729.12
- Selection · Shuffled · after · 421.49, 374.06, 336.47, 336.84, 365.52
- Selection repeat · Bench · before · 327.15, 328.64, 330.97, 334.45, 335.87, 344.99, 333.63, 337.49, 334.97, 337.18, 355.17, 346.59, 340.90, 354.01, 337.83
- Selection repeat · Bench · after · 332.16, 330.79, 332.48, 329.89, 337.15, 336.89, 331.45, 334.95, 338.38, 342.92, 339.64, 339.57, 337.02, 348.93, 341.80
- PNG · Isles · before · 669.37, 671.79, 677.23, 672.46, 687.50
- PNG · Isles · after · 668.08, 675.52, 686.55, 673.43, 670.14
- PNG · ShuffledIsles · before · 974.28, 956.99, 963.17, 1009.00, 982.73
- PNG · ShuffledIsles · after · 667.13, 662.52, 676.27, 723.63, 674.24

</details>

## Preview 9

I extracted the Windows x64 build of `c52790f` and compared it with the unmodified Java 2.9 JAR using the same fixtures, script and settings as preview 8. Each program used one processing worker. Export allowed four file writers. Each pair started two fresh processes in alternating order. Each row below reports the median of five timed runs after one warmup. The harness samples peak working set every 5 ms.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 370.87 | 1620.33 | 4.37× | 12.95 | 703.97 |
| Surface PNG, 16,384 generated chunks | 704.51 | 2817.22 | 4.00× | 26.26 | 674.74 |
| Surface PNG, 225 full 1.19.4 chunks | 374.52 | 2570.02 | 6.86× | 20.55 | 316.16 |
| Chunk export, 14,758 selected chunks | 270.75 | 869.68 | 3.21× | 13.52 | 242.48 |
| Selection, 1,048,576 generated chunks | 2170.64 | 8860.86 | 4.08× | 13.53 | 1184.01 |

All 30 pairs including warmups matched. The selection checks compare complete sorted CSV rows. Image checks compare decoded RGBA values and export checks cover relative paths and all bytes of all 144 files. These comparisons include launch and output costs. The small real-terrain image is particularly sensitive to startup time. The generated selection fixtures have simple compressed terrain. Timings use a warm operating system cache.

I also launched the extracted desktop with an empty application cache on the 4,096-region fixture. It had 32 workers and reported the first terrain batch at 476 ms, all 4,096 regions at 4,479 ms, zero failed tiles and a peak working set of 128.38 MiB at the last check. The next GPUI callback after Ctrl+0 took 2.16 ms, including 0.68 ms of preparation. This single check measures response to navigation separately from full-detail tile completion and display presentation. Other build activity on the machine may affect this observation. See the controlled comparison under **Desktop zoom test after preview 8** below.

<details>
<summary>All preview 9 measured process pairs</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 370.87 / 12.95 | 1631.58 / 705.39 |
| Selection | 2 | 381.13 / 12.93 | 1622.83 / 703.97 |
| Selection | 3 | 361.46 / 12.96 | 1620.33 / 702.13 |
| Selection | 4 | 371.42 / 12.95 | 1572.85 / 694.80 |
| Selection | 5 | 358.22 / 12.93 | 1566.41 / 704.85 |
| Generated PNG | 1 | 704.42 / 26.41 | 2783.85 / 674.74 |
| Generated PNG | 2 | 702.84 / 26.23 | 3027.98 / 695.02 |
| Generated PNG | 3 | 704.51 / 26.22 | 2856.84 / 671.97 |
| Generated PNG | 4 | 724.24 / 26.26 | 2817.22 / 678.20 |
| Generated PNG | 5 | 724.34 / 26.27 | 2794.96 / 674.70 |
| FastAnvil PNG | 1 | 389.31 / 20.65 | 2670.84 / 345.07 |
| FastAnvil PNG | 2 | 374.52 / 20.09 | 2539.05 / 313.52 |
| FastAnvil PNG | 3 | 379.83 / 20.39 | 2570.02 / 317.82 |
| FastAnvil PNG | 4 | 362.40 / 20.55 | 2599.77 / 310.55 |
| FastAnvil PNG | 5 | 349.66 / 20.59 | 2485.33 / 316.16 |
| Export | 1 | 295.96 / 13.52 | 978.28 / 238.42 |
| Export | 2 | 256.43 / 13.52 | 873.95 / 246.77 |
| Export | 3 | 353.42 / 13.53 | 869.68 / 241.88 |
| Export | 4 | 270.75 / 13.52 | 852.23 / 242.48 |
| Export | 5 | 266.42 / 13.52 | 863.07 / 246.38 |
| Million-chunk selection | 1 | 2177.05 / 13.66 | 8927.13 / 1183.23 |
| Million-chunk selection | 2 | 2178.37 / 13.51 | 8860.86 / 1186.38 |
| Million-chunk selection | 3 | 2164.23 / 13.52 | 8804.74 / 940.89 |
| Million-chunk selection | 4 | 2170.64 / 13.65 | 8872.98 / 1185.30 |
| Million-chunk selection | 5 | 2166.63 / 13.53 | 8832.11 / 1184.01 |

</details>

## Preview 8

The Windows x64 CLI extracted from the package at `55bba6f` and the unmodified Java 2.9 JAR each ran one warmup and five measured runs per task on the same machine in alternating order. Both used one processing worker and allowed four file writers on export. Each row shows the median elapsed time from process start through output and the median peak working set sampled every 5 ms.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 361.54 | 1610.79 | 4.46× | 12.95 | 701.84 |
| Surface PNG, 16,384 generated chunks | 697.72 | 2826.27 | 4.05× | 26.39 | 684.85 |
| Surface PNG, 225 full 1.19.4 chunks | 382.88 | 2501.13 | 6.53× | 20.30 | 314.45 |
| Chunk export, 14,758 selected chunks | 262.69 | 867.56 | 3.30× | 13.49 | 239.18 |
| Selection, 1,048,576 generated chunks | 2135.43 | 8789.98 | 4.12× | 13.55 | 1184.24 |
| Selection, 4,194,304 generated chunks | 11566.54 | 61893.25 | 5.35× | 15.47 | 944.09 |

All 36 pairs, including warmups, matched. We compared sorted selections of 14,758, 104,849 and 419,428 CSV rows, all RGBA pixels in each image and every relative path and byte across the 144 exported region files. The OS file cache was warm. Each image had a fresh application cache. The generated selections use simple terrain. Startup costs are particularly significant for the small FastAnvil fixture. These ratios apply to the tested CLI workloads.

To reproduce the largest case, run these PowerShell commands with the extracted CLI and the unmodified release JAR. The first Java warmup reached the harness’s default 60-second cutoff. The full six-pair series was restarted with a 180-second limit per process for both programs. The interrupted run is excluded. Reserve at least 18 GiB of free disk space. The fixture contains 4,096 complete region files.

```powershell
& $rust -m fixture --side 64 -o target/scale64
./scripts/benchmark.ps1 -Jar $jar -Rust $rust -World target/scale64 -Threads 1 -TimeoutSeconds 180
```

### First view of 4,194,304 chunks

I opened the same generated world at the default window size using `MCA Selector.exe --debug -w target/scale64`. The machine reported 32 Rayon workers. Both launches completed every visible region with zero tile failures. The diagnostic log measures time from application initialization to the next GPUI frame after workers finish. These are single observations of Rust with warm OS caches, independent of the Java comparisons.

| Application cache | First terrain | All 4,096 regions | Peak working set | CPU seconds | Render intervals |
|---|---:|---:|---:|---:|---:|
| Empty | 417 ms | 4,165 ms | 151.78 MiB | 18.14 | 222 |
| Populated | 318 ms | 532 ms | 145.02 MiB | 1.95 | 33 |

The packaged desktop selected 419,428 chunks for `InhabitedTime < 1200`. A separate reload test retained that selection. At this zoom the app displays coarse terrain and sampled selection masks. The interval count includes waits between batches and does not measure monitor frame rate.

On earlier builds of this same fixture with an empty terrain cache, three preview workers and polling took 7,729 ms with 1,108 intervals and a peak of 130.85 MiB. Using twelve workers for coarse terrain took 4,441 ms with 631 intervals and 148.31 MiB. After switching to notifications on worker completion, the same test took 4,380 ms with 225 intervals and 149.55 MiB. These exploratory runs show the memory tradeoff of the larger pool.

### Integrity and compatibility

* The 1.19.4 verifier checked all 676 records, 1,546,603 replacements, heightmaps, starts and references. Partial imports covered 288 mineshaft pieces, six entrances and 44 references. The generated 1.12.2 verifier checked 65,536 block states, 16,384 replacements and four selection comparisons.
* Sums agreed with the original Java overlay code on 19 of 20 cases spanning ten metrics over two selections. For the remaining block count, the original skipped a uniform section at chunk (6, 16), Y = −1. Independent decoding confirmed 847,495 matching blocks versus 843,399 reported by Java. With the [upstream fix proposed in #641](https://github.com/Querz/mcaselector/pull/641), all 20 matched. None of the timed comparisons used patches.
* The separate script, split directory, reference distance, 19 language table and two translation report checks passed again. The seven pinned version fixtures reproduced the results described under preview 7, including the known 117-pixel difference in the custom-height biome case.
* Release tests passed in desktop (83) and headless (62) configurations including shared tests. The RTX 4090 shader check and Windows JDK 24 transfer-format test passed separately. Windows shell metadata and file versions were checked on both executables. Live clipboard exchange between running editors remains unverified.

<details>
<summary>Individual timed runs</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 352.26 / 12.96 | 1632.29 / 700.89 |
| Selection | 2 | 361.54 / 12.94 | 1610.79 / 703.80 |
| Selection | 3 | 352.00 / 12.95 | 1603.67 / 700.62 |
| Selection | 4 | 361.57 / 12.95 | 1607.18 / 701.84 |
| Selection | 5 | 371.79 / 12.95 | 1675.20 / 703.08 |
| Generated PNG | 1 | 699.23 / 26.21 | 2853.62 / 677.69 |
| Generated PNG | 2 | 697.72 / 26.63 | 2819.64 / 680.62 |
| Generated PNG | 3 | 720.90 / 26.26 | 2826.27 / 705.78 |
| Generated PNG | 4 | 691.07 / 26.62 | 2824.62 / 686.34 |
| Generated PNG | 5 | 685.11 / 26.39 | 2931.86 / 684.85 |
| FastAnvil PNG | 1 | 376.15 / 20.54 | 2501.13 / 314.48 |
| FastAnvil PNG | 2 | 401.96 / 20.59 | 2575.36 / 311.44 |
| FastAnvil PNG | 3 | 382.88 / 20.25 | 2588.14 / 314.45 |
| FastAnvil PNG | 4 | 385.00 / 20.30 | 2435.09 / 316.11 |
| FastAnvil PNG | 5 | 382.75 / 20.23 | 2496.68 / 303.22 |
| Export | 1 | 248.95 / 13.48 | 867.56 / 239.18 |
| Export | 2 | 274.80 / 13.49 | 825.07 / 234.62 |
| Export | 3 | 262.69 / 13.48 | 934.74 / 250.99 |
| Export | 4 | 264.89 / 13.49 | 848.30 / 251.01 |
| Export | 5 | 255.65 / 13.51 | 891.50 / 237.82 |
| Million-chunk selection | 1 | 2140.97 / 13.52 | 8688.91 / 1184.91 |
| Million-chunk selection | 2 | 2135.43 / 13.53 | 8805.61 / 1184.24 |
| Million-chunk selection | 3 | 2152.29 / 13.66 | 8747.33 / 1184.47 |
| Million-chunk selection | 4 | 2122.33 / 13.55 | 8789.98 / 1183.44 |
| Million-chunk selection | 5 | 2132.71 / 13.61 | 8826.22 / 1184.12 |
| Four-million-chunk selection | 1 | 11560.74 / 15.45 | 59335.29 / 941.10 |
| Four-million-chunk selection | 2 | 12008.12 / 15.70 | 64620.79 / 950.64 |
| Four-million-chunk selection | 3 | 11566.54 / 15.47 | 61181.77 / 944.09 |
| Four-million-chunk selection | 4 | 11640.88 / 15.71 | 62748.39 / 739.07 |
| Four-million-chunk selection | 5 | 11463.21 / 15.41 | 61893.25 / 952.59 |

</details>

## Desktop zoom test after preview 8

Opening the 4,096-region fixture exposed a long pause when zooming straight to full detail. To reproduce, open the generated 64 × 64 region world with `--debug`, allow every region to load, press **Ctrl+0**, wait for full resolution, press **F** and repeat. For this comparison both Windows release builds used the same populated cache, 1,280 × 820 window and camera center. The first build used the per-image cleanup path at `0532878` with the same timing hooks as the second.

| Rust build | Reset 1 | Reset 2 | Return to overview |
|---|---:|---:|---:|
| Explicit image release for every region | 11,212.67 ms | 11,391.01 ms | 3.91 ms |
| GPUI frame-end image release | 1.27 ms | 2.65 ms | 3.55 ms |

The desktop now releases its own image handles in a batch. GPUI can clear unused texture entries at frame end, avoiding repeated scans of every resident image. The table uses `view_change next_ms` in the debug log. It measures from the command handler to the next GPUI frame callback after preparing the changed view. Full-detail rendering continues asynchronously. These observations describe the UI stall on this machine, independent of CLI performance and monitor refresh.

## Preview 7

The packaged Windows x64 CLI was built from `b7f711b`. Each task used the unmodified MCA Selector 2.9 JAR, one warmup pair and five timed pairs in alternating order on the same machine. Both programs used one processing worker. The export test allowed four file writers in each program. The medians below include startup and all output writes. The harness sampled peak working sets every 5 ms.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 380.72 | 1661.81 | 4.36× | 12.96 | 697.58 |
| Surface PNG, 16,384 generated chunks | 709.52 | 2896.91 | 4.08× | 26.38 | 686.38 |
| Surface PNG, 225 full 1.19.4 chunks | 355.30 | 2594.43 | 7.30× | 20.32 | 311.61 |
| Chunk export, 14,758 selected chunks | 251.30 | 869.69 | 3.46× | 13.49 | 235.62 |
| Selection, 1,048,576 generated chunks | 2299.14 | 8911.02 | 3.88× | 13.60 | 941.72 |

All 30 pairs, including warmups, produced the same outputs. The checks compared sorted selections with 14,758 and 104,849 CSV rows, every RGBA pixel in both PNG workloads and all relative paths and bytes across the 144 exported files. The OS file cache was warm. Each PNG run got a fresh application cache. Startup affects the small 1.19.4 fixture substantially. The CLI results cover these specific workloads. They do not establish general performance or interactive frame rates for arbitrary worlds.

### Desktop checks

The Windows release build was tested with German and Japanese labels on the generated 16,384-chunk island map. Switching languages preserved the loaded map and persisted the language separately from view settings. The shader check ran on the RTX 4090.

The optional Java interoperability test exercised the JDK 24 Windows data transfer implementation in memory, using the format ID registered by Rust. Six selections crossed the format boundary in both directions, including inverted masks, 512 partially selected regions and Unicode folder names. No live clipboard data was used. An end-to-end paste between two running editors is still unverified.

### Integrity checks

* The 1.19.4 verifier checked all 676 records including 1,546,603 changed blocks, heightmaps, starts and references. The partial-height import test covered 288 mineshaft pieces, six entrances and 44 references.
* The generated 1.12.2 check examined 65,536 block states, 16,384 replacements and four Java selection comparisons.
* Six inline scripts and one script file produced the same selection as Java. An independent reader confirmed the 85 selected terrain records received the expected long value. All 939 unselected payloads retained their exact bytes in Rust. Java re-encoded them with equivalent NBT. The scripted DataVersion overlay and the native metric produced identical PNG files.
* Seven pinned FastNBT samples, including a 640-block world and Forge terrain, preserved pristine records byte-for-byte and restored intentionally damaged maps. A contradictory custom-height column stopped publication. Six renders matched Java exactly. The remaining 117 different pixels were explained by the reference renderer's custom-height biome fallback. See README.md for the control cases.
* The split-directory tests compared a selection and three region files byte-for-byte with Java 2.9 and exercised late failures and rollback. Structure-reference tests agreed on the eight- and nine-chunk boundary in both directions. All 19 translation tables and both translation reports matched Java line-for-line.
* The release builds passed 75 desktop tests and 60 headless tests, including shared library checks. The GPU check and optional AWT check ran separately.

<details>
<summary>Individual timed runs</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 399.81 / 12.93 | 1661.81 / 705.10 |
| Selection | 2 | 365.48 / 12.96 | 1655.57 / 703.18 |
| Selection | 3 | 362.64 / 12.94 | 1776.48 / 694.17 |
| Selection | 4 | 394.47 / 12.97 | 1740.77 / 697.58 |
| Selection | 5 | 380.72 / 12.98 | 1621.67 / 695.02 |
| Generated PNG | 1 | 693.47 / 26.39 | 2839.63 / 686.38 |
| Generated PNG | 2 | 716.90 / 26.19 | 3350.03 / 696.50 |
| Generated PNG | 3 | 708.71 / 26.18 | 2823.14 / 673.91 |
| Generated PNG | 4 | 727.27 / 26.38 | 2898.44 / 678.50 |
| Generated PNG | 5 | 709.52 / 26.60 | 2896.91 / 705.05 |
| FastAnvil PNG | 1 | 352.50 / 21.69 | 2567.48 / 294.03 |
| FastAnvil PNG | 2 | 355.30 / 21.79 | 2594.43 / 316.91 |
| FastAnvil PNG | 3 | 383.42 / 20.27 | 2559.24 / 311.61 |
| FastAnvil PNG | 4 | 377.90 / 20.32 | 2796.89 / 304.85 |
| FastAnvil PNG | 5 | 355.23 / 20.25 | 2622.70 / 343.79 |
| Export | 1 | 251.30 / 13.48 | 895.04 / 229.95 |
| Export | 2 | 247.24 / 13.49 | 869.69 / 231.94 |
| Export | 3 | 291.29 / 13.50 | 865.56 / 235.62 |
| Export | 4 | 250.92 / 13.49 | 1174.39 / 244.04 |
| Export | 5 | 254.75 / 13.47 | 850.34 / 236.01 |
| Million-chunk selection | 1 | 2289.71 / 13.52 | 8885.17 / 1184.08 |
| Million-chunk selection | 2 | 2299.14 / 13.54 | 9019.64 / 1184.07 |
| Million-chunk selection | 3 | 2245.38 / 13.66 | 8911.02 / 934.78 |
| Million-chunk selection | 4 | 2416.06 / 13.60 | 8809.30 / 941.72 |
| Million-chunk selection | 5 | 2372.87 / 13.66 | 9200.45 / 937.60 |

</details>

## Preview 6

The packaged Windows x64 CLI was built from `5858bdb`. Each task used the unmodified MCA Selector 2.9 JAR, one warmup pair and five timed pairs in alternating order on the same machine. Both programs used one processing worker. The export test allowed four file writers in each program. The medians below include startup and all output writes. The harness sampled peak working sets every 5 ms.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 373.10 | 1648.04 | 4.42× | 12.88 | 699.62 |
| Surface PNG, 16,384 generated chunks | 703.44 | 2834.20 | 4.03× | 26.32 | 681.86 |
| Surface PNG, 225 full 1.19.4 chunks | 378.61 | 2514.75 | 6.64× | 20.28 | 314.63 |
| Chunk export, 14,758 selected chunks | 282.51 | 924.89 | 3.27× | 13.39 | 244.55 |
| Selection, 1,048,576 generated chunks | 2163.68 | 9083.40 | 4.20× | 13.45 | 939.36 |

All 30 pairs, including warmups, produced the same outputs. The checks compared sorted selections with 14,758 and 104,849 CSV rows, every RGBA pixel in both PNG workloads and all relative paths and bytes across the 144 exported files. The OS file cache was warm. Each PNG run got a fresh application cache. Startup affects the small 1.19.4 fixture substantially. The CLI results cover these specific workloads. They do not establish general performance or interactive frame rates for arbitrary worlds.

### Desktop checks

On the generated 1,048,576-chunk fixture, Windows displayed the whole terrain and activity map at 4% zoom. In a development run, a separate process polled a fresh SQLite cache every 100 ms. All 1,024 terrain previews had been written 1.96 seconds after launch, including monitoring overhead. The peak process working set through that point was 90.82 MiB. This single observation covers cache population. It excludes later zoom and overlay work. At 11% and 31% zoom, hovering over chunk (124, −115) reported the expected 11,477 inhabited ticks. A later build corrected stale hover text after Fit and refreshed all tiles at the destination resolution.

The desktop test also subtracted 1,634 matches from a full selection of 16,384 generated chunks. A native script added the same 1,634 chunks back. One undo step returned to 14,750 selected chunks.

### Integrity checks

* The 1.19.4 verifier checked all 676 records including 1,546,603 changed blocks, heightmaps, starts and references. The partial-height import test covered 288 mineshaft pieces, six entrances and 44 references.
* The generated 1.12.2 check examined 65,536 block states, 16,384 replacements and four Java selection comparisons.
* Six inline scripts and one script file produced the same selection as Java. An independent reader confirmed the 85 selected terrain records received the expected long value. All 939 unselected payloads retained their exact bytes in Rust. Java re-encoded them with equivalent NBT. The scripted DataVersion overlay and the native metric produced identical PNG files.
* The multiresolution preview test checked rendered pixels against exported cache images and verified tint values and chunk indices at strides of 1, 2, 4, 8 and 16 blocks.

<details>
<summary>Individual timed runs</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 385.02 / 12.88 | 1646.22 / 699.62 |
| Selection | 2 | 360.00 / 12.87 | 1631.62 / 704.64 |
| Selection | 3 | 358.23 / 12.88 | 1659.65 / 698.57 |
| Selection | 4 | 378.76 / 12.90 | 1648.04 / 709.96 |
| Selection | 5 | 373.10 / 12.88 | 1659.26 / 698.22 |
| Generated PNG | 1 | 703.44 / 26.32 | 2866.85 / 674.47 |
| Generated PNG | 2 | 693.58 / 26.14 | 2834.00 / 682.82 |
| Generated PNG | 3 | 703.37 / 26.18 | 2834.20 / 683.66 |
| Generated PNG | 4 | 712.87 / 26.32 | 2885.87 / 681.86 |
| Generated PNG | 5 | 712.73 / 26.34 | 2746.46 / 667.78 |
| FastAnvil PNG | 1 | 381.93 / 20.52 | 2611.30 / 328.37 |
| FastAnvil PNG | 2 | 378.61 / 20.24 | 2597.52 / 314.63 |
| FastAnvil PNG | 3 | 377.74 / 20.19 | 2514.75 / 312.77 |
| FastAnvil PNG | 4 | 394.00 / 20.54 | 2507.26 / 292.04 |
| FastAnvil PNG | 5 | 377.92 / 20.28 | 2471.50 / 316.62 |
| Export | 1 | 282.51 / 13.39 | 924.89 / 228.84 |
| Export | 2 | 289.44 / 13.38 | 967.07 / 245.10 |
| Export | 3 | 280.17 / 14.45 | 911.35 / 233.34 |
| Export | 4 | 252.17 / 13.38 | 1029.99 / 248.82 |
| Export | 5 | 411.82 / 13.44 | 899.89 / 244.55 |
| Million-chunk selection | 1 | 2156.55 / 13.49 | 8851.86 / 934.19 |
| Million-chunk selection | 2 | 2184.48 / 13.45 | 8942.10 / 1183.27 |
| Million-chunk selection | 3 | 2141.43 / 13.39 | 9083.40 / 731.25 |
| Million-chunk selection | 4 | 2186.59 / 13.45 | 9181.66 / 939.36 |
| Million-chunk selection | 5 | 2163.68 / 13.58 | 9271.54 / 940.22 |

</details>

## Preview 5

The Windows x64 CLI built from `1eb12c5` was compared with an unmodified Java 2.9 JAR. The machine and fixture definitions follow below. For each task the harness ran one warmup pair and five measured pairs, alternating execution order. Each program used one processing worker. Export used four file writers in both cases. Time includes fresh process startup, file reads and writing the result. Peak working sets were sampled every 5 ms. The table reports medians.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 379.86 | 1667.92 | 4.39× | 12.86 | 702.57 |
| Surface PNG, 16,384 generated chunks | 720.79 | 2864.23 | 3.97× | 26.11 | 674.16 |
| Surface PNG, 225 full 1.19.4 chunks | 367.56 | 2554.77 | 6.95× | 20.23 | 310.86 |
| Chunk export, 14,758 selected chunks | 273.37 | 924.52 | 3.38× | 13.42 | 245.27 |
| Selection, 1,048,576 generated chunks | 2285.76 | 8999.55 | 3.94× | 13.45 | 941.56 |

All 30 pairs, including warmups, produced matching results. The selection checks compared sorted CSVs with 14,758 and 104,849 rows. The PNG checks compared dimensions and every RGBA pixel. The chunk export compared paths and bytes for all 144 output files. OS file caching was warm, and PNG tests used fresh application caches. The small FastAnvil workload is sensitive to startup time. These measurements apply to these CLI workloads only. They do not measure interactive frame rates or arbitrary save files.

### Million-chunk reproduction

This generated world occupies about 4.01 GiB in 1,024 regions. Choose a new output directory. Use the packaged console executable and PowerShell 7.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
& $rust -m fixture --side 32 -o target/scale32
./scripts/benchmark.ps1 -Jar path/to/mcaselector-2.9.jar -World target/scale32 -Rust $rust -Threads 1
```

In the native interface, a one-worker scan of this world using 128 OR clauses was cancelled after progress was visible. A pre-existing selection of 1,024 chunks remained selected. This was a manual behavior check, separate from the timings.

### Additional compatibility checks

* The independent 1.19.4 verifier decoded 676 records, checked 1,546,603 replacements, four nonempty structure reference types and nine start points. The original fixture digest was checked before the run. The original was never opened for editing.
* Nine Java and Rust structure-filter CSVs matched, including 80 mineshaft references. An inverted shipwreck test selected 1,018 slots, 670 of which had generated chunks.
* The generated 1.12.2 check examined 65,536 states and 16,384 replacements. All eight unselected records stayed byte-identical. Java and Rust agreed on four before/after queries.
* Eight concurrent tile workers opened the same fresh SQLite database in a cold-start regression test. All 60 test databases passed integrity and WAL checks over ten repetitions.

<details>
<summary>Individual timed runs</summary>

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 391.56 / 12.86 | 1682.10 / 702.57 |
| Selection | 2 | 381.56 / 12.86 | 1680.79 / 703.29 |
| Selection | 3 | 370.15 / 12.86 | 1638.32 / 694.72 |
| Selection | 4 | 372.37 / 13.43 | 1642.56 / 696.63 |
| Selection | 5 | 379.86 / 12.88 | 1667.92 / 704.06 |
| Generated PNG | 1 | 702.02 / 26.09 | 2789.89 / 670.02 |
| Generated PNG | 2 | 714.65 / 26.11 | 2864.23 / 674.13 |
| Generated PNG | 3 | 720.79 / 26.10 | 3028.56 / 674.16 |
| Generated PNG | 4 | 742.83 / 26.41 | 2932.14 / 688.91 |
| Generated PNG | 5 | 740.41 / 26.28 | 2777.77 / 683.20 |
| FastAnvil PNG | 1 | 426.65 / 20.18 | 2693.61 / 289.64 |
| FastAnvil PNG | 2 | 381.88 / 20.42 | 2544.95 / 310.85 |
| FastAnvil PNG | 3 | 367.56 / 20.23 | 2512.62 / 310.86 |
| FastAnvil PNG | 4 | 361.74 / 20.14 | 2554.77 / 314.54 |
| FastAnvil PNG | 5 | 361.93 / 20.43 | 2749.35 / 314.07 |
| Export | 1 | 278.07 / 13.39 | 975.51 / 235.50 |
| Export | 2 | 249.15 / 13.41 | 946.08 / 249.18 |
| Export | 3 | 273.99 / 13.43 | 924.52 / 245.27 |
| Export | 4 | 245.46 / 13.42 | 914.96 / 247.49 |
| Export | 5 | 273.37 / 13.42 | 831.26 / 236.51 |
| Million-chunk selection | 1 | 2285.76 / 13.45 | 9231.90 / 941.56 |
| Million-chunk selection | 2 | 2276.31 / 13.38 | 8880.86 / 936.54 |
| Million-chunk selection | 3 | 2320.56 / 13.42 | 8999.55 / 1185.41 |
| Million-chunk selection | 4 | 2312.70 / 13.45 | 8907.06 / 941.68 |
| Million-chunk selection | 5 | 2273.50 / 13.45 | 9006.93 / 936.79 |

</details>

## Preview 4

These results use the packaged Windows x64 CLI built from `30b1ed1` and the unmodified MCA Selector 2.9 JAR. The machine, fixture generation and one-processing-worker protocol are described below. The export also explicitly sets four write workers for both programs. Each workload used a warmup pair followed by five timed pairs in alternating order. Times include process startup and writing the result. Memory is the median of the measured process peaks.

| Workload | Rust ms | Java ms | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| Selection, 147,456 generated chunks | 361.63 | 1631.28 | 4.51× | 12.84 | 699.85 |
| Surface PNG, 16,384 generated chunks | 696.50 | 2810.34 | 4.03× | 26.20 | 678.45 |
| Surface PNG, 225 full 1.19.4 chunks | 373.85 | 2547.74 | 6.81× | 20.39 | 314.57 |
| Chunk export, 14,758 selected chunks | 274.99 | 884.03 | 3.21× | 13.39 | 233.05 |

All 24 pairs including warmups matched. The checks compare sorted selection rows, every decoded RGBA pixel and the relative path and bytes of all 144 exported files. These are CLI measurements on two generated fixtures and one public test region. The small 1.19.4 render is sensitive to startup cost. These figures cannot establish interactive frame rates or speed on arbitrary saves.

### Export and data integrity

With a fresh temporary output per run, the first Rust export median was 1,124.72 ms. A bounded file sync queue reduced that to 862.03 ms. Reopening the staged files for header validation accounted for 674 ms of a diagnostic run in the Windows temporary directory. The current build reads back the headers on the original file handles and still waits for all region sync calls to complete before publication. The diagnostic run is separate from the timed results.

For reproduction, use the selection fixture described below. Run the following with a fresh CSV path.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
& $rust -m select -w target/bench-world -q "InhabitedTime < 1200" -o target/export.csv --process-threads 1
./scripts/benchmark.ps1 -Jar path/to/mcaselector-2.9.jar -Rust $rust -World target/bench-world -Threads 1 -WriteThreads 4 -ExportSelection target/export.csv
```

The independent fixture verifier checked all 676 records, the 225 selected full chunks and 1,546,603 changed block states. Cache image comparisons were separate. Across the 16 generated terrain regions and one public 1.19.4 region, 85 of 85 PNGs at zoom levels 1 through 16 matched the original Java pixels. At level 32 Java 2.9 rendered just one occupied pixel in each tile. After applying the [coordinate fix](https://github.com/Querz/mcaselector/pull/640) to Java, all 102 decoded images matched Rust. No patched JAR was used for performance comparisons.

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 355.13 / 12.82 | 1616.13 / 694.79 |
| Selection | 2 | 361.63 / 12.85 | 1631.28 / 706.61 |
| Selection | 3 | 386.50 / 12.85 | 1800.74 / 699.85 |
| Selection | 4 | 355.77 / 12.84 | 1633.74 / 702.17 |
| Selection | 5 | 367.85 / 12.84 | 1595.25 / 695.95 |
| Generated PNG | 1 | 722.42 / 26.20 | 2726.91 / 674.84 |
| Generated PNG | 2 | 711.85 / 26.02 | 2893.34 / 680.67 |
| Generated PNG | 3 | 696.50 / 26.07 | 2810.34 / 678.45 |
| Generated PNG | 4 | 696.45 / 26.20 | 2743.04 / 673.92 |
| Generated PNG | 5 | 689.44 / 26.21 | 2897.60 / 685.25 |
| FastAnvil PNG | 1 | 360.56 / 19.95 | 2571.08 / 291.05 |
| FastAnvil PNG | 2 | 373.85 / 20.09 | 2547.74 / 345.84 |
| FastAnvil PNG | 3 | 350.56 / 21.64 | 2489.86 / 314.57 |
| FastAnvil PNG | 4 | 387.51 / 20.39 | 2609.39 / 314.89 |
| FastAnvil PNG | 5 | 382.50 / 20.52 | 2540.99 / 312.92 |
| Export | 1 | 249.99 / 13.41 | 840.84 / 233.05 |
| Export | 2 | 274.99 / 13.39 | 893.39 / 231.14 |
| Export | 3 | 278.45 / 13.37 | 1071.47 / 236.93 |
| Export | 4 | 288.49 / 13.37 | 848.81 / 230.85 |
| Export | 5 | 251.30 / 13.59 | 884.03 / 240.58 |

## Staged filter evaluation

This comparison uses the preview 3 CLI and a release build with staged filter evaluation. As with the Java comparison, the OS cache was warm, each process had one worker, order alternated and the reported values are medians of five pairs after a warmup. CSV files were byte-identical in all six pairs per query. Each test includes process startup. These numbers compare two Rust builds.

| Fixture | Query | Preview 3 ms | Staged ms |
|---|---|---:|---:|
| 144 regions | `Palette contains sand AND Circle contains "0;0;32"` | 544.28 | 54.74 |
| 144 regions | `Palette contains sand AND InhabitedTime < 1200` | 591.54 | 366.71 |
| 144 regions | `InhabitedTime < 1200 AND Timestamp > 1700001000` | 330.54 | 63.64 |
| 144 regions | `InhabitedTime < 1200` | 341.60 | 339.08 |
| Generated terrain | `Palette contains stone` | 139.65 | 137.84 |
| FastAnvil | `(Palette contains stone AND InhabitedTime > 1) OR (Status = full AND Timestamp > 1)` | 98.17 | 59.54 |

## Preview 3

Windows x64 build `b6e5d67` used the same one-worker protocol, Java 2.9, machine and generated fixtures as preview 2. Process times include startup, file reads and writing output. A warmup pair precedes five measured pairs with alternating order. All 18 pairs agreed on sorted CSV rows or decoded RGBA pixels. The table shows medians. Memory is the peak working set sampled by the harness.

| Workload | Rust | Java | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| InhabitedTime < 1200, 147,456 chunks | 377.02 ms | 1670.43 ms | 4.43× | 12.82 | 702.21 |
| Surface PNG, 16,384 generated chunks | 682.37 ms | 2855.72 ms | 4.19× | 26.12 | 682.13 |
| Surface PNG, 225 full chunks from FastAnvil | 343.22 ms | 2592.29 ms | 7.55× | 20.07 | 312.12 |

The third workload uses an unmodified copy of [FastAnvil's public Java 1.19.4 test region](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.19.4.mca) under `region/r.0.0.mca`. Select `Status = full` to export a 240 × 240 image. Decoded RGBA SHA-256 was `97ba2d4e663e0b669bc3549a0290b2c0d6ea8b22d44d706e0be21335fa3cb98e`. Startup dominates this small job. These ratios are specific to the measured CLI workloads. They do not establish overall GUI speed or parity for all save versions.

An independent nbtlib and NumPy reader verified all 676 records and timestamps after heightmap repair. A separate stone-to-gold edit changed 1,546,603 blocks, preserved every other block state, and left all 451 unselected records intact. The input digest remained unchanged. See `scripts/validate_anvil.py` for the repeatable check.

| Workload | Pair | Rust ms / MiB | Java ms / MiB |
|---|---:|---:|---:|
| Selection | 1 | 379.31 / 12.80 | 1670.43 / 711.43 |
| Selection | 2 | 374.79 / 12.83 | 1645.37 / 703.69 |
| Selection | 3 | 377.02 / 12.82 | 1673.74 / 701.30 |
| Selection | 4 | 392.43 / 12.82 | 1657.59 / 695.79 |
| Selection | 5 | 350.46 / 12.79 | 1771.94 / 702.21 |
| Generated PNG | 1 | 692.34 / 26.14 | 2842.08 / 676.04 |
| Generated PNG | 2 | 696.30 / 26.13 | 2842.91 / 682.13 |
| Generated PNG | 3 | 679.62 / 26.00 | 2931.32 / 709.14 |
| Generated PNG | 4 | 681.65 / 25.92 | 2870.64 / 677.99 |
| Generated PNG | 5 | 682.37 / 26.12 | 2855.72 / 686.05 |
| FastAnvil PNG | 1 | 336.77 / 20.05 | 2627.87 / 313.92 |
| FastAnvil PNG | 2 | 337.66 / 20.03 | 2555.09 / 311.16 |
| FastAnvil PNG | 3 | 343.22 / 20.12 | 2521.10 / 313.58 |
| FastAnvil PNG | 4 | 381.59 / 20.11 | 2595.79 / 312.12 |
| FastAnvil PNG | 5 | 368.41 / 20.07 | 2592.29 / 312.11 |

## Preview 2

The extracted CLI at `d1b56e9` and the unmodified Java 2.9 JAR used the same machine, input, command options and one processing worker per run. The timings include a fresh process through completion. Each workload had a warmup pair and five alternating measured pairs. The results below are medians. These generated fixtures are simple, and the measurements do not predict game-save times, GUI latency or performance on every Minecraft version.

| Workload | Rust | Java | Java / Rust | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|---:|
| InhabitedTime < 1200, 147,456 chunks | 373.15 ms | 1,668.88 ms | 4.47× | 12.82 | 698.07 |
| Surface PNG, 16,384 chunks | 724.93 ms | 2,839.54 ms | 3.92× | 25.90 | 681.90 |

All twelve selection CSVs matched after sorting the 14,758 rows. For the second workload, JavaFX 21 supplied Java's UI runtime. The programs rendered all 16 generated terrain regions with default shading and fresh application cache directories. The filesystem cache was warm. FFmpeg checked both dimensions and decoded 8-bit RGBA data outside the timed interval. All twelve 2,048 × 2,048 PNGs matched at every pixel, SHA-256 `b9802fd175099db4456e21af1607121d245941fa049cdf2c214ee144a92c600a`. The compressed files differ.

| Run | Selection Rust ms / MiB | Selection Java ms / MiB | PNG Rust ms / MiB | PNG Java ms / MiB |
|---|---:|---:|---:|---:|
| 1 | 387.84 / 12.82 | 1668.88 / 697.63 | 729.32 / 25.84 | 2835.43 / 673.89 |
| 2 | 390.66 / 12.85 | 1828.01 / 698.07 | 723.92 / 26.36 | 2890.36 / 675.97 |
| 3 | 357.30 / 12.82 | 1679.56 / 700.03 | 699.53 / 25.91 | 2815.20 / 683.43 |
| 4 | 373.15 / 12.82 | 1666.04 / 697.02 | 725.58 / 25.90 | 2839.54 / 681.90 |
| 5 | 372.70 / 12.82 | 1629.70 / 701.57 | 724.93 / 25.89 | 2917.94 / 702.68 |

For the image workload, put FFmpeg and ffprobe on PATH and set `$javaFx` to the JavaFX SDK lib directory or the semicolon-separated module JAR paths. The example assumes a packaged build.

```powershell
$rust = "target/package/MCA Selector/mca-selector-cli.exe"
& $rust -m fixture --terrain --side 4 -o target/isles
& $rust -m select -w target/isles -q 'Status = full' -o target/isles.csv
./scripts/benchmark.ps1 -Jar path/to/mcaselector-2.9.jar -Rust $rust -World target/isles -Threads 1 -ImageSelection target/isles.csv -JavaFxModulePath $javaFx
```

## Earlier selection benchmarks

This measures a fresh CLI process through CSV completion with a warm filesystem cache. It includes process startup, world discovery, NBT filtering and writing. It does not measure interactive rendering, startup with a cold disk, or typical modded saves.

The baseline is [MCA Selector 2.9](https://github.com/Querz/mcaselector/releases/tag/2.9) with Oracle JDK 24.0.2. Rust 1.100.1 MSVC release, Windows 11, i9-14900K, 64 GiB. Both programs read the same 144 dense regions with 147,456 generated Java Edition chunks. Each chunk has one section with a uniform palette and deterministic metadata. Each process gets one processing worker. The harness alternates order after an unmeasured warmup pair and checks sorted CSV lines for exact equality. Peak working set is sampled using the Windows process high-water mark at 5 ms intervals. The Java executable is the one in the JDK, bypassing the Oracle launcher shim.

| Measured run | Rust ms | Java ms | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|
| 1 | 335.62 | 1593.48 | 6.23 | 700.39 |
| 2 | 340.46 | 1594.38 | 6.24 | 706.01 |
| 3 | 345.97 | 1593.49 | 6.24 | 700.74 |
| 4 | 354.21 | 1602.64 | 6.24 | 695.42 |
| 5 | 334.77 | 1593.30 | 6.25 | 702.53 |
| Median | 340.46 | 1593.49 | 6.24 | 700.74 |

The median wall time ratio was 4.68× on this workload before linking the desktop interface. All 14,758 rows matched for each pair. The fixture's independent check is `(193*x + 317*z) mod 12000 < 1200` with Euclidean remainder over both coordinates in -192 through 191.

## Desktop-linked executable

After integrating GPUI and the renderer, the CLI in commit e009b58 was remeasured on the same files. The median ratio was 4.25× with one processing worker. All 14,758 rows matched on every run. This measurement includes desktop libraries linked into the command-line executable. No window or GPU device is created in selection mode.

| Run | Rust ms | Java ms | Rust peak MiB | Java peak MiB |
|---|---:|---:|---:|---:|
| 1 | 379.74 | 1593.01 | 12.68 | 698.03 |
| 2 | 346.82 | 1643.37 | 12.70 | 703.85 |
| 3 | 381.45 | 1582.73 | 12.66 | 702.97 |
| 4 | 348.28 | 1611.67 | 12.70 | 702.25 |
| 5 | 374.39 | 1569.67 | 12.66 | 700.50 |
| Median | 374.39 | 1593.01 | 12.68 | 702.25 |

## Reproduce with PowerShell 7

```powershell
cargo build --release --locked
target/release/mca-selector.exe --mode fixture --side 12 --output target/bench-world
./scripts/benchmark.ps1 -Jar path/to/mcaselector-2.9.jar -World target/bench-world -Threads 1
```

Use a new fixture path or reuse the existing fixture for further measurements. The script creates a fresh output directory under the system temporary directory.

## Parallel baseline anomaly

One four-worker run of the Java release emitted 14,637 rows. All 121 missing entries belonged to region (2, 4). Another run stalled around 45% with multiple process threads in fastutil lookups inside Selection.merge at line 437. The process was stopped after collecting a Java thread dump. The upstream issue appears intermittent. No four-worker time ratio is claimed. The Rust CSVs checked against the fixture formula agreed with it.

## Additional checks

The [upstream merge fix](https://github.com/Querz/mcaselector/pull/636) was also applied to a separate local copy of the Java release. All 12 measured four-worker comparisons plus a warmup completed with the expected CSV. This modified JAR was excluded from the performance comparison.

A separate synthetic 1,024-chunk world was edited in eight ways. For each of GZIP, ZLIB, LZ4 and uncompressed encoding, 64 records were written inline and then in a separate trial as external MCC payloads. Java 2.9 read the expected 64 changed inhabited times for all eight cases. The Rust check additionally tested the codec, timestamp and biome.

On a generated 16-region terrain fixture, streaming NBT from a single open file per tile took 685 ms to export a 2,048 × 2,048 PNG, down from 1,287 ms using the original per-chunk lookup in the Rust renderer. The images were byte-identical. Both SQLite caches started empty. This was a single exploratory pair, separate from the Java comparison.

A 6,144 × 6,144 export of the 144-region benchmark fixture took 2,293 ms and 166.68 MiB peak working set with the full-frame Rust exporter at `6f54654`. The first strip-based build took 821 ms and 50.58 MiB with up to four tile workers. Both started with empty SQLite caches. FFmpeg decoded both files to the same RGBA SHA-256 digest, `989ff25c7c38a488ef8c6e13f97898e89b0b5c2cc5d6a67567ace030bc1209f8`. This is a single before-and-after Rust observation on a low-entropy fixture.

A desktop smoke test moved a 13 × 10 chunk selection from the generated island map by (+125, +39) chunks into empty space. Java 2.9 selected exactly the expected 130 coordinates at X 73 through 85 and Z −13 through −4. All 16 original terrain region files matched their copied counterparts byte for byte.

## Radius expansion

Starting with the same 14,758-row CSV, a radius of 32 chunks and one worker, the original Rust implementation in preview 1 took a median 668.95 ms. The row-span implementation took 45.63 ms. These include process startup, world indexing and CSV input/output. Five alternating-order pairs followed a warmup pair. All twelve outputs were byte-identical. This comparison measures Rust revisions only.

```powershell
target/release/mca-selector.exe -m select -w target/bench-world -q 'InhabitedTime < 1200' -o centers.csv
target/release/mca-selector.exe -m select -w target/bench-world -s centers.csv --radius 32 --process-threads 1 -o expanded.csv
```

## Filter compatibility

On the 16-region island fixture, Java 2.9 and Rust matched for circle, inhabited time and status, biome, quoted block palette, DataVersion with yPos, local timestamp, four synthetic player locations and four spawn points. This included negative fractional player positions. Two intentional differences surfaced.

* The 2.9 region shortcut skipped a valid chunk at (−1, 0). The newer upstream coordinate matcher checks the whole region. Rust evaluates the stored coordinates.
* With `minecraft:full`, the 2.9 border filter selected all 16,384 chunks for `Border > 0`. Rust selected the 508 perimeter chunks. Testing the [proposed Java fix](https://github.com/Querz/mcaselector/pull/637) on the release classpath produced the same 508 coordinates. Separate one-region checks preserved the results for `full` and `features`.

A vertical import moved all 1,024 chunks of a generated region by +32 chunks on X and +3 sections on Y. The 512 × 512 PNG of layer 52 in the original matched layer 100 in the new region byte for byte. Java 2.9 selected the expected 256 sand chunks in that region. The automated section tests cover partial merges, negative heights, nested passengers, POI, ticks, block entities, missing sidecars, post-processing lists and out-of-range rollback.

A desktop NBT editor smoke test changed InhabitedTime to 726543L at (9, −8) in a fresh copy of the island map. Java 2.9 returned just that coordinate. Only r.0.-1.mca differed from the source. Automated tests cover lists, arrays, compounds, multi-layer persistence and rejection of stale source data.

The desktop went to chunk (9, −8) and reported its original 11,201 inhabited ticks under the pointer. A separate one-region CLI image with a 0 to 12,000 activity range produced byte-identical PNGs in the Windows desktop-linked and CPU-only builds. A Direct3D 12 test separately confirmed color order and alpha on the RTX 4090.
