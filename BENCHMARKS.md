# Selection benchmark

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

## Reproduce with PowerShell 7

```powershell
cargo build --release --locked
target/release/mca-selector.exe --mode fixture --side 12 --output target/bench-world
./scripts/benchmark.ps1 -Jar path/to/mcaselector-2.9.jar -World target/bench-world -Threads 1
```

Use a new fixture path or reuse the existing fixture for further measurements. The script creates a fresh output directory under the system temporary directory.

## Parallel baseline anomaly

One four-worker run of the Java release emitted 14,637 rows. All 121 missing entries belonged to region (2, 4). Another run stalled around 45% with multiple process threads in fastutil lookups inside Selection.merge at line 437. The process was stopped after collecting a Java thread dump. The upstream issue appears intermittent. No four-worker time ratio is claimed. The Rust CSVs checked against the fixture formula agreed with it.
