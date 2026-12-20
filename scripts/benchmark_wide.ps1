#Requires -Version 7
# Read a single 64-region row from a generated --side 64 world.
param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [Parameter(Mandatory)][string]$Fixture,
    [Parameter(Mandatory)][string]$Results,
    [ValidateRange(1,20)][int]$Runs=5
)
$ErrorActionPreference='Stop'
$world=(Resolve-Path -LiteralPath $Fixture).Path
foreach($x in -32..31) {
    if(!(Test-Path -LiteralPath "$world/region/r.$x.0.mca" -PathType Leaf)){throw "Missing region $x,0"}
}
$exe=@{Before=(Resolve-Path -LiteralPath $Before).Path;After=(Resolve-Path -LiteralPath $After).Path}
$work=(New-Item -ItemType Directory -Path $Results).FullName
$selection=Join-Path $work 'row.csv'
-32..31 | ForEach-Object {"$_;0"} | Set-Content -LiteralPath $selection -Encoding utf8

function Measure-MapExport([string]$build,[string]$mode,[int]$pair) {
    $folder=(New-Item -ItemType Directory -Path "$work/$mode-$pair-$build").FullName
    $image=Join-Path $folder 'image.png'
    $info=[Diagnostics.ProcessStartInfo]::new($exe[$build])
    $info.UseShellExecute=$false
    $info.CreateNoWindow=$true
    $info.Environment['LOCALAPPDATA']=$folder
    $options=@('-m','image','-w',$world,'-o',$image,'-s',$selection,'--process-threads','4')
    if ($mode -ne 'Terrain') {
        $options+=@('--overlay-type',$mode,'--overlay-min-value','0','--overlay-max-value','12000')
        if($mode -eq 'Path') { $options+=@('--overlay-data','region/InhabitedTime') }
    }
    foreach($option in $options) { $info.ArgumentList.Add($option) }
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $p=[Diagnostics.Process]::Start($info)
    [long]$peak=0
    try {
        while(!$p.WaitForExit(5)) {
            if($timer.Elapsed.TotalSeconds -gt 300) { $p.Kill();$p.WaitForExit();throw "Export timed out" }
            $p.Refresh()
            try { $peak=[Math]::Max($peak,$p.PeakWorkingSet64) } catch { if(!$p.HasExited){throw} }
        }
        $timer.Stop()
        if($p.ExitCode -or !(Test-Path -LiteralPath $image)){throw "Failed $mode $pair $build"}
    } finally { $p.Dispose() }
    [PSCustomObject]@{Mode=$mode;Pair=$pair;Build=$build;Milliseconds=[Math]::Round($timer.Elapsed.TotalMilliseconds,2);PeakMiB=[Math]::Round($peak/1MB,2);SHA256=(Get-FileHash -LiteralPath $image).Hash}
}
foreach($mode in 'Terrain','InhabitedTime','Path') {
    $expected=$null
    $samples=foreach($pair in 0..$Runs) {
        $order=if($pair%2) {@('Before','After')}else{@('After','Before')}
        foreach($build in $order) {
            $record=Measure-MapExport $build $mode $pair
            if(!$expected) { $expected=$record.SHA256 }
            if($expected -cne $record.SHA256){throw "Image mismatch $mode $build $pair"}
            $record | Export-Csv -LiteralPath "$work/runs.csv" -Append
            if($pair) { $record }
        }
    }
    $samples | Format-Table Mode,Pair,Build,Milliseconds,PeakMiB | Out-Host
    "All $mode images matched $expected"
}
