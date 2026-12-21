# Windows benchmarks

[Back to MCA Selector](../README.md) · [Test guide](testing.md) · [Earlier measurements](benchmark-history.md)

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

The timer runs from launch through process exit. Peak working set was sampled every 5 ms. Image pairs used fresh application caches. The OS file cache can affect large scans. Compare within each pair. These CLI measurements do not predict every save or GUI latency. See [reproduction commands](#reproduce-the-cli-benchmarks) for fixture generation.

In a separate [desktop zoom test](#zooming-during-a-scan) during an activity scan, all four center tiles reached full resolution in a median 20.15 ms on 4,194,304 single-state chunks and 21.11 ms on 2,166,784 terrain chunks. Each world had two warmups and seven timed jumps.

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

On the 16,384-chunk terrain fixture, copying a world with `ReplaceBlocks=stone=stone` took a median 72.70 ms in preview 16 and 160.30 ms in [preview 15](benchmark-history.md#windows-preview-15). This rule leaves the blocks unchanged, so the new build can copy records without decoding them. This measures an identity rule only.

Each CLI ran `-m change -w target/bench-isles --fields ReplaceBlocks=stone=stone --process-threads 1 --write-threads 4 -o NEW_FOLDER` once to warm up and ten times in alternating order. Timing covers launch through exit. All 17 files in each of the 22 copies and in the source matched the original SHA-256 hashes.

### Pre-1.13 block counts

On the 4,096-chunk fixture, preview 15 counted 52,113,408 stone blocks in a median 131.92 ms, compared with 144.33 ms in [preview 14](benchmark-history.md#windows-preview-14). The lookup table now uses a 16-bit mask per ID and skips plant lookups for unrelated filters. For a lilac search, the median increased from 182.59 to 190.45 ms. Both builds found the same four complete regions in that search. For each test we used one processing thread, ran one warmup pair and timed seven pairs, alternating launch order. These two measurements include launch and output.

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

Using the fixture [below](#reproduce-the-cli-benchmarks) and Python 3.11 or newer, run `python scripts/benchmark_legacy.py PATH_TO_PREVIEW_15 PATH_TO_DEVELOPMENT_CLI target/bench-legacy --runs 15`.

A second run compared [the build before banner support](https://github.com/vetoul/mca-selector-rust/commit/b85f684) with the new two-ID scan for block entities. On the same 4,096 chunks, median times fell from 127.72 to 120.36 ms for lilac, 122.62 to 116.74 ms for stone, 111.56 to 103.67 ms for absent diamond blocks and 184.02 to 177.01 ms for both stone and lilac. Counting stone took 126.90 and 123.33 ms respectively. All 85 pairs (one warmup and 16 timed pairs per workload) returned the expected selection or count of 52,113,408. This fixture tests the cost of checking for special blocks in ordinary terrain.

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

A separate zero-offset import used 16,384 generated terrain chunks, four processing workers, two writers and a fresh destination containing one empty region file outside the import area. Java 2.9 skips destinations with no region files. Six timed runs per build followed a warmup. Each trial checked region names, slots, timestamps and decoded NBT, reusing verified file hashes when outputs matched exactly.

| Build | Median ms |
|---|---:|
| Preview 13 | 71.00 |
| Current Rust build with entity ID checks | 87.29 |
| Java 2.9 | 1,313.00 |

The extra ID scan costs time on this fixture, which has no live entities. It prevents a paste from a cloned save from reusing IDs. Separate tests verify passenger and leash references. A Rust-only comparison kept the ID scan enabled and measured the effect of streaming fully allocated region files.

| Physical sector order | Before streaming | With streaming |
|---|---:|---:|
| Sequential | 87.96 ms | 87.58 ms |
| Shuffled | 157.93 ms | 81.60 ms |

These are medians of 14 alternating pairs after a warmup, comparing [`5f50268`](https://github.com/vetoul/mca-selector-rust/commit/5f50268) with [`a4a49fd`](https://github.com/vetoul/mca-selector-rust/commit/a4a49fd). The sequential ranges overlap. Streaming requires a full selection, no free sectors and no pending changes to the records in that layer.

### Vertical imports

On 4,096 generated chunks, copying section 3 down to section 2 took a median **110.48 ms in the packaged Rust CLI and 1,143.29 ms in Java 2.9**. Both CLIs used four processing workers, two writers and fresh identical copies. The six timed runs followed a warmup and reversed launch order each round. Timings include application startup and writing the result. Fixture creation and verification are separate.

Every output retained section 3, added the expected section 2 and matched the chunk timestamps, slots, block states, biomes and remaining fields. The check accepts Java’s extra empty tick and block entity lists and differences in section ordering. A second test shifts upward. This fixture stores only one terrain section per chunk. Rust copied all 4,096 sections up to section 4, while Java 2.9 kept only the original sections. The upward case is excluded from the timing comparison.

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
cargo test --release --locked --test preview -- --ignored --nocapture
$env:MCA_SELECTOR_TILE_REGION = (Resolve-Path "path/to/1.19.4.mca").Path
cargo test --release --locked --test preview -- --ignored --nocapture
```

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

## Zooming during a scan

A hidden GPUI window fits the generated world, turns on Activity and requests 48 coarse tiles. After a 20 ms timer it resets zoom to 100%. Timing starts with the zoom command and ends when a draw has all four center tiles at full resolution with no pending work. It includes map rendering and scheduling. It excludes monitor presentation and Java.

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

## Repeated numeric filters

These measurements compare two Rust index layouts. The desktop keeps the most recent eligible field for adjusting filter thresholds. The old layout stored a value for every slot in a nonconstant region. The new layout stores values only for generated chunks, using the world’s existing occupancy mask to recover coordinates.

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

```powershell
cargo test --release --locked --bin mca-selector time_visible_clear -- --ignored --nocapture
cargo test --release --locked --no-default-features --test cache_clear time_cached_regions -- --ignored --nocapture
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

For the pre-1.13 search, download the pinned [FastAnvil 1.12 sample](https://github.com/owengage/fastnbt/blob/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9/fastanvil/resources/1.12.chunk). The fixture builder verifies its Git blob ID and copies the terrain to 4,096 chunk positions. This repeated sample measures numeric block decoding. Use it only for read benchmarks.

```powershell
python scripts/legacy_fixture.py path/to/1.12.chunk target/bench-legacy
./scripts/benchmark.ps1 -Rust $exe -Jar $jar -World target/bench-legacy -Query "Palette contains stone"
& $exe --process-threads 1 -w target/bench-legacy -m sum --overlay-type "#Blocks" --overlay-data stone
```

The expected sum is 52,113,408. Each of the four regions fits on a single line of the selection CSV.

The counters comparison generates a separate world, shuffles its sectors and sets both `InhabitedTime` and `LastUpdate`. It checks every chunk against the expected tags and timestamp. For the Rust output it also checks the decompressed bytes, including tag order.

Use `--side 32` and `--side 64` for the larger selections. Pass `-TimeoutSeconds 180` for the largest world. Allow at least 17 GiB of free space for that fixture. To compare import implementations, generate a shuffled copy with `scripts/shuffle_fixture.py`, then supply `--baseline PATH_TO_EARLIER_RUST_EXE --baseline-only --runs 14` to the import check.
