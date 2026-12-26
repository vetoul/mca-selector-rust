#Requires -Version 7
param([Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference='Stop'
$metadata = cargo metadata --format-version 1 --locked --features package-cli --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -AsHashtable
if ($LASTEXITCODE) { throw 'Failed to resolve the Windows dependency graph' }
$out=[Text.StringBuilder]::new()
[void]$out.AppendLine("MCA Selector — third-party notices")
[void]$out.AppendLine("Windows x86-64 build graph, including build tools. Additional license texts are in licenses/.")
[void]$out.AppendLine().AppendLine('PrismarineJS minecraft-data    MIT')
[void]$out.AppendLine('https://github.com/PrismarineJS/minecraft-data/tree/0472b895985a7be903a86dfd8ce814c1edb8d8d2')
[void]$out.AppendLine('See licenses/minecraft-data.txt.')
foreach ($pkg in ($metadata.packages | Sort-Object name, version)) {
    if ($pkg.name -eq 'mca-selector') {continue}
    $dir=Split-Path -Parent $pkg.manifest_path
    [void]$out.AppendLine().AppendLine(('=' * 72)).AppendLine("$($pkg.name) $($pkg.version)    $($pkg.license)")
    [void]$out.AppendLine($pkg.repository)
    $names=$pkg.authors | ForEach-Object { $_ -replace ' *<.*?>','' }
    [void]$out.AppendLine(($names -join ', '))
    $files=@(Get-ChildItem -LiteralPath $dir -File | Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|UNLICENSE|UNLICENCE)([._-].*)?$')
    # The Windows adapter and consumer share the workspace's licenses.
    if ($pkg.name -eq 'accesskit' -and $pkg.source -like 'git+https://github.com/vetoul/accesskit*') {
        [void]$out.AppendLine("Windows thread shutdown fix: $($pkg.source)")
        foreach ($name in 'LICENSE-APACHE', 'LICENSE-MIT', 'LICENSE.chromium') {
            $files+=Get-Item -LiteralPath (Join-Path $dir "../$name")
        }
    }
    if ($pkg.name -eq 'libdeflate-sys') {
        $files+=Get-Item -LiteralPath (Join-Path $dir 'libdeflate/COPYING')
    }
    if (!$files.Count) {
        $fileName=switch ($pkg.name) {
            'seahash' {'seahash.txt'}
            'taffy' {'taffy.txt'}
            'hexf-parse' {'CC0-1.0.txt'}
            'clipboard-win' {'BSL-1.0.txt'}
            default {
                if ($pkg.license -match 'Apache-2.0') {'Apache-2.0.txt'}
                else {throw "Review license for $($pkg.name)"}
            }
        }
        [void]$out.AppendLine("See licenses/$fileName.")
    }
    foreach ($file in $files) {
        $contents=[IO.File]::ReadAllText($file.FullName)
        # On Windows, Git can check out GPUI's license symlinks as plain relative paths.
        if ($pkg.source -like 'git+https://github.com/vetoul/gpui*' -and $file.Name -eq 'LICENSE-APACHE') {
            if ($contents.Trim() -match '^(\.\./){2,3}LICENSE-APACHE$') {
                $contents=[IO.File]::ReadAllText((Join-Path $dir $contents.Trim()))
            }
            if (!$contents.Contains('Apache License') -or !$contents.Contains('Zed Industries')) {
                throw "Incomplete GPUI license for $($pkg.name)"
            }
        }
        # Plotters 0.3.7 packages all point to the same repository license.
        # https://github.com/plotters-rs/plotters/blob/cb7791f6814024d85aa6f9968e73051a4b295bf0/LICENSE
        if ($pkg.name -in @('plotters','plotters-backend','plotters-svg') -and
            $pkg.version -eq '0.3.7' -and $contents.Trim() -eq '../LICENSE') {
            $contents=[IO.File]::ReadAllText((Join-Path $PSScriptRoot '../licenses/plotters.txt'))
        }
        if ($contents.Trim() -match '^(\.\./)+(LICENSE|LICENCE|COPYING|NOTICE)[\w.-]*$') {
            throw "Unresolved license path for $($pkg.name)"
        }
        [void]$out.AppendLine().AppendLine($file.Name).AppendLine($contents)
    }
}
[IO.File]::WriteAllText($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputFile),$out.ToString())
