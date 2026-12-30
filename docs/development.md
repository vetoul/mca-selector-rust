[MCA Selector](../README.md)

# Build on Windows

Use stable Rust with the MSVC x64 toolchain, Visual Studio C++ build tools and a Windows SDK. Run the following in PowerShell 7.

```powershell
cargo build --locked --release
cargo test --locked --release
cargo test --locked --release --lib gpu:: -- --ignored --nocapture
cargo test --locked --release --test sampling -- --ignored --nocapture
cargo clippy --release --locked --all-targets -- -D warnings
./scripts/package.ps1
```

The GPU library tests need a Direct3D 12 adapter. The sampling test uses a hidden GPUI window on a Windows desktop and checks pixels rendered by Direct3D 11. The package is written to `target/package/MCA-Selector-Windows-x64.zip`. To keep a development build separate, use `./scripts/package.ps1 -OutputDirectory target/development`. Relative paths start at the repository root. The Cargo binary is `target/release/mca-selector.exe`. Use `--no-default-features` for a CLI-only build. See [measurements and reproduction](benchmarks.md) and [how to run every optional Windows test](testing.md#run-the-optional-windows-tests).

A `+dev` suffix in **Help**, the Windows file properties or `mca-selector-cli.exe --version` identifies a development build. Its README links to the last published Windows package. Record the Git commit with local test results since several development builds can share a version.

The packaging script builds the GUI first. It embeds that executable’s SHA-256 digest in the smaller console build using the `package-cli` feature. Calls with `--mode open` or no mode verify and launch the adjacent GUI with the original arguments. All other modes run in the console executable alone. If signing binaries, sign the GUI before calculating its digest.

The packaging script enables thin link-time optimization for the console executable and uses one code generation unit for the application crate. This adds build time and can cause Cargo to rebuild dependencies on the first packaging run. The desktop and ordinary Cargo builds keep their usual settings. To reproduce CLI measurements, benchmark the executable extracted from the ZIP.

## Optional Groovy precompilation

Ordinary builds need no JDK. For faster startup of [trusted Groovy scripts](scripting.md#trusted-groovy-scripts), you can compile the adapter in `rust/src/bridge.groovy` when packaging. Use a JDK with Java 21 or newer and a trusted copy of the [MCA Selector 2.9 JAR](https://github.com/Querz/mcaselector/releases/tag/2.9). In a fresh PowerShell session, run

```powershell
$env:MCA_SELECTOR_BRIDGE_JAR = (Resolve-Path '.\mcaselector-2.9.jar').Path
try {
    ./scripts/package.ps1 -OutputDirectory target/development
} finally {
    Remove-Item Env:MCA_SELECTOR_BRIDGE_JAR
}
```

The build checks the JAR's SHA-256 against `8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267` before invoking the included Groovy compiler on a private copy. It embeds five Java 21 classes in each executable for the worker, script loader, color dispatch, web color parser and saved Path overlays. The JDK and JAR stay out of the package. The setting only affects compilation. Users still choose and authorize their own local JAR for each operation.

Packaging and ordinary builds use `rust/src/bridge_loader.groovy` to compile the built-in adapter. Only the small loader goes on the command line. Precompilation reads the adapter from the private build directory. At runtime, a source build sends the built-in adapter through a pipe, keeping Windows command lines short. The Rust worker sends the approved script only after the startup handshake.

After receiving the terrain path, the adapter initializes Groovy's metaclass registry while the main thread loads Java's world configuration. The main thread waits for the adapter and applies the remaining settings before compiling the approved script. Script initialization and callbacks stay on that thread.

For the user script, the adapter keeps Groovy’s normal resolver when the JDK appears in its [bytecode version table](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilerConfiguration.java). On a newer JDK it asks the [JVM class loader](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java) to resolve types during compilation. This avoids retrying a script after a failure.

## Project layout

- `rust/src` contains the GPUI app, CLI and shared world operations.
- `rust/tests` covers file formats, filters, editing and data integrity.
- `rust/data` contains translation catalogs and version-specific lookup tables.
- `scripts` contains the Windows packaging, benchmark and independent verification tools.

## Test changes

Run `cargo test --locked --release --no-default-features` for the CLI-only configuration. Use temporary fixtures or copies with separate backups for world edits. The [validation guide](testing.md) covers independent NBT checks and comparisons against Java 2.9.

See [credits](credits.md) for the source and licenses of the generated tables.

## Publishing

Keep routine test builds local and GitHub previews in draft. Publish tested Windows releases with a version tag and the ZIP checksum. Put setup and the current download in the README, detailed changes in the guides and a short summary of user-visible changes in the release notes.

The ZIP uses an explicit file list and fixed timestamps in `scripts/package.ps1`. With the same packaging runtime and identical input bytes, repeated packaging yields the same checksum. Separate compiler runs can still produce different executables. Update it when adding a guide or license. Extract the ZIP into a new directory to check both executables, the notices and the bundled guides before publishing.

Before publishing, keep both tested executables together in a separate directory. Build the ZIP again after updating the guides. With Python 3.11 or later, check that the final download contains those exact binaries, the current guides, working local links, the matching release URLs and the expected notices.

```powershell
python scripts/check_package.py target/package/MCA-Selector-Windows-x64.zip --tested "path/to/tested binaries"
```

The check reads the archive without executing it and verifies the x64 headers and Windows subsystems. Run it on the packaging checkout so file contents and line endings match.

On Windows, add `--smoke` to run the two trusted local executables in `--tested` after their bytes match the archive. The checks cover paired launch, rejection of missing or mismatched companions and a standalone scan. The CLI must report the correct version through all three aliases and log a scan without recording the world path. Both executables must select the expected 85 chunks in a temporary world without changing any world files.
