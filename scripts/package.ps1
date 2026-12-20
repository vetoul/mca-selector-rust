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
    $version=(cargo metadata --format-version 1 --locked --no-deps | ConvertFrom-Json).packages |
        Where-Object name -EQ 'mca-selector' | Select-Object -ExpandProperty version
    if (!$version -or $LASTEXITCODE) { throw 'Cannot read the package version' }
    foreach ($name in 'MCA Selector.exe','mca-selector-cli.exe') {
        $info=(Get-Item -LiteralPath (Join-Path $out $name)).VersionInfo
        if ($info.ProductName -ne 'MCA Selector' -or $info.OriginalFilename -ne $name -or
            $info.ProductVersion -ne $version -or $info.FileVersion -ne $version) {
            throw "Windows version information mismatch in $name"
        }
    }
    $reported=& (Join-Path $out 'mca-selector-cli.exe') --version
    if ($LASTEXITCODE -or $reported -ne "MCA Selector $version") { throw 'CLI version mismatch' }
    Copy-Item -LiteralPath 'README.md','LICENSE' -Destination $out
    $docs=New-Item -ItemType Directory -Force -Path (Join-Path $out 'docs')
    Copy-Item -Path 'docs/*.md' -Destination $docs -Force
    $licenses=New-Item -ItemType Directory -Force -Path (Join-Path $out 'licenses')
    Copy-Item -Path 'licenses/*.txt' -Destination $licenses -Force
    & "$PSScriptRoot/notices.ps1" -OutputFile (Join-Path $out 'THIRD-PARTY.txt')
    Compress-Archive -LiteralPath $out.FullName -DestinationPath 'target/package/MCA-Selector-Windows-x64.zip' -Force
    Get-FileHash -LiteralPath 'target/package/MCA-Selector-Windows-x64.zip'
} finally {
    Pop-Location
}
