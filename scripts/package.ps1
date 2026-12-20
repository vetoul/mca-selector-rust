$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Release build failed' }
    $out = New-Item -ItemType Directory -Force -Path 'target/package/MCA Selector'
    Copy-Item -LiteralPath 'target/release/mca-selector.exe' -Destination (Join-Path $out 'MCA Selector.exe')
    Copy-Item -LiteralPath 'README.md','LICENSE' -Destination $out
    Copy-Item -LiteralPath 'licenses' -Recurse -Destination $out -Force
} finally {
    Pop-Location
}
