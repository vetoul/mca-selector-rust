#Requires -Version 7
param([Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference='Stop'
$metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -AsHashtable
if ($LASTEXITCODE) { throw 'Failed to resolve the Windows dependency graph' }
$out=[Text.StringBuilder]::new()
[void]$out.AppendLine("MCA Selector — third-party notices")
[void]$out.AppendLine("Windows x86-64 build graph, including build tools. Additional license texts are in licenses/.")
foreach ($pkg in ($metadata.packages | Sort-Object name, version)) {
    if ($pkg.name -eq 'mca-selector') {continue}
    $dir=Split-Path -Parent $pkg.manifest_path
    [void]$out.AppendLine().AppendLine(('=' * 72)).AppendLine("$($pkg.name) $($pkg.version)    $($pkg.license)")
    [void]$out.AppendLine($pkg.repository)
    $names=$pkg.authors | ForEach-Object { $_ -replace ' *<.*?>','' }
    [void]$out.AppendLine(($names -join ', '))
    $files=@(Get-ChildItem -LiteralPath $dir -File | Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|UNLICENSE|UNLICENCE)([._-].*)?$')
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
        [void]$out.AppendLine().AppendLine($file.Name).AppendLine([IO.File]::ReadAllText($file.FullName))
    }
}
[IO.File]::WriteAllText($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputFile),$out.ToString())
