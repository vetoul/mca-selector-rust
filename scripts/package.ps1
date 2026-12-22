#Requires -Version 7
param([ValidateNotNullOrEmpty()][string]$OutputDirectory = 'target/package')

$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $out = New-Item -ItemType Directory -Force -Path (Join-Path $OutputDirectory 'MCA Selector')
    cargo build --release --locked --features windowed
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    Copy-Item -LiteralPath 'target/release/mca-selector.exe' -Destination (Join-Path $out 'MCA Selector.exe')
    # Bind editor launches to the matching windowed executable. Batch
    # commands don't load the GUI or open the companion executable.
    $previous = $env:MCA_SELECTOR_GUI_SHA256
    try {
        $env:MCA_SELECTOR_GUI_SHA256 = (Get-FileHash -LiteralPath (Join-Path $out 'MCA Selector.exe') -Algorithm SHA256).Hash
        # Limit the extra link-time work to the packaged console executable.
        $cliOptions = @(
            '--config', 'profile.release.package.mca-selector.codegen-units=1'
            '--config', "profile.release.lto='thin'"
        )
        cargo build --release --locked --no-default-features --features package-cli @cliOptions
        if ($LASTEXITCODE) { throw 'Command-line build failed' }
    } finally {
        $env:MCA_SELECTOR_GUI_SHA256 = $previous
    }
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
    # Keep the archive independent of whatever a previous build or local
    # testing may have left in the unpacked output directory.
    $sources = @(
        'README.md', 'LICENSE'
        'docs/desktop.md', 'docs/cli.md', 'docs/scripting.md', 'docs/testing.md'
        'docs/credits.md', 'docs/development.md', 'docs/benchmarks.md', 'docs/benchmark-history.md'
        'licenses/Apache-2.0.txt', 'licenses/BSL-1.0.txt', 'licenses/CC0-1.0.txt'
        'licenses/conic-worldmap.txt', 'licenses/mca-selector.txt', 'licenses/minecraft-data.txt'
        'licenses/seahash.txt', 'licenses/taffy.txt'
    )
    foreach ($folder in 'docs', 'licenses') {
        $null = New-Item -ItemType Directory -Force -Path (Join-Path $out $folder)
    }
    foreach ($file in $sources) {
        Copy-Item -LiteralPath $file -Destination (Join-Path $out $file) -Force
    }
    & "$PSScriptRoot/notices.ps1" -OutputFile (Join-Path $out 'THIRD-PARTY.txt')

    $files = @('MCA Selector.exe', 'mca-selector-cli.exe', 'THIRD-PARTY.txt') + $sources
    $zip = Join-Path $out.Parent.FullName 'MCA-Selector-Windows-x64.zip'
    $temp = Join-Path $out.Parent.FullName ("MCA-Selector-{0}.tmp" -f [guid]::NewGuid())
    $archive = [IO.Compression.ZipFile]::Open($temp, [IO.Compression.ZipArchiveMode]::Create)
    try {
        try {
            foreach ($file in $files) {
                $source = Get-Item -LiteralPath (Join-Path $out $file) -Force
                if (!$source.Length -or $source.LinkType) { throw "Invalid package file $file" }
                # Do not let checkout times or regenerated notices change the ZIP digest.
                $entry = $archive.CreateEntry("MCA Selector/$file")
                $entry.LastWriteTime = [DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
                $inputStream = $source.OpenRead()
                try {
                    $outputStream = $entry.Open()
                    try {
                        $inputStream.CopyTo($outputStream)
                    } finally {
                        $outputStream.Dispose()
                    }
                } finally {
                    $inputStream.Dispose()
                }
            }
        } finally {
            $archive.Dispose()
        }
        Move-Item -LiteralPath $temp -Destination $zip -Force
    } finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
    }
    Get-FileHash -LiteralPath $zip
} finally {
    Pop-Location
}
