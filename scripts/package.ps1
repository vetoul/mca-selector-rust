#Requires -Version 7
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $out = New-Item -ItemType Directory -Force -Path 'target/package/MCA Selector'
    cargo build --release --locked --features windowed
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    Copy-Item -LiteralPath 'target/release/mca-selector.exe' -Destination (Join-Path $out 'MCA Selector.exe')
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Command-line build failed' }
    Copy-Item -LiteralPath 'target/release/mca-selector.exe' -Destination (Join-Path $out 'mca-selector-cli.exe')
    Copy-Item -LiteralPath 'README.md','LICENSE','BENCHMARKS.md' -Destination $out
    $licenses=New-Item -ItemType Directory -Force -Path (Join-Path $out 'licenses')
    Copy-Item -Path 'licenses/*.txt' -Destination $licenses -Force
    & "$PSScriptRoot/notices.ps1" -OutputFile (Join-Path $out 'THIRD-PARTY.txt')
    Compress-Archive -LiteralPath $out.FullName -DestinationPath 'target/package/MCA-Selector-Windows-x64.zip' -Force
    Get-FileHash -LiteralPath 'target/package/MCA-Selector-Windows-x64.zip'
} finally {
    Pop-Location
}
