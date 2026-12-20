#Requires -Version 7
param(
    [Parameter(Mandatory)][string]$Jar,
    [Parameter(Mandatory)][string]$World,
    [string]$Rust = "$PSScriptRoot/../target/release/mca-selector.exe",
    [string]$Query = 'InhabitedTime < 1200',
    [int]$Threads = 1,
    [int]$Runs = 5
)
$ErrorActionPreference='Stop'
$work=New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("mca-bench-"+[guid]::NewGuid()))
$worldPath=(Resolve-Path -LiteralPath $World).Path
$jarPath=(Resolve-Path -LiteralPath $Jar).Path
$rustPath=(Resolve-Path -LiteralPath $Rust).Path
$javaHome=(java -XshowSettings:properties -version 2>&1 | Select-String "java.home = " | Select-Object -First 1).Line.Split("=",2)[1].Trim()
$javaPath=(Resolve-Path -LiteralPath (Join-Path $javaHome "bin/java.exe")).Path
Write-Host "Using $javaPath"
Write-Host "Outputs in $work"
function Measure-SelectorRun([string]$program,[string]$output) {
    $info=[Diagnostics.ProcessStartInfo]::new()
    $info.UseShellExecute=$false
    $info.CreateNoWindow=$true
    $info.RedirectStandardOutput=$true
    $info.RedirectStandardError=$true
    $info.FileName=if ($program -eq 'Java') {$javaPath} else {$rustPath}
    if ($program -eq 'Java') {
        $info.ArgumentList.Add('-jar')
        $info.ArgumentList.Add($jarPath)
    }
    foreach ($param in @('--mode','select','--world',$worldPath,'--query',$Query,'--output',$output,'--process-threads',"$Threads")) {
        $info.ArgumentList.Add($param)
    }
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $p=[Diagnostics.Process]::Start($info)
    $stdout=$p.StandardOutput.ReadToEndAsync()
    $stderr=$p.StandardError.ReadToEndAsync()
    [long]$peak=0
    while (!$p.WaitForExit(5)) {
        if ($timer.Elapsed.TotalSeconds -gt 60) {
            $p.Kill()
            $p.WaitForExit()
            throw "Benchmark timeout for $program after 60 seconds"
        }
        $p.Refresh()
        try { $peak=[Math]::Max($peak,$p.PeakWorkingSet64) } catch { if (!$p.HasExited) { throw } }
    }
    $timer.Stop()
    if ($p.ExitCode -or !(Test-Path -LiteralPath $output)) {throw ($stderr.Result+$stdout.Result)}
    $p.Dispose()
    [PSCustomObject]@{Program=$program;Milliseconds=[math]::Round($timer.Elapsed.TotalMilliseconds,2);PeakMiB=[math]::Round($peak/1MB,2)}
}
$rows=foreach ($i in 0..$Runs) {
    $order=if ($i%2) {@('Rust','Java')}else{@('Java','Rust')}
    foreach ($program in $order) {
        $result=Measure-SelectorRun $program "$work/$program-$i.csv"
        if ($i) { $result }
    }
    $a=[IO.File]::ReadAllLines("$work/Java-$i.csv")
    $b=[IO.File]::ReadAllLines("$work/Rust-$i.csv")
    [Array]::Sort($a,[StringComparer]::Ordinal)
    [Array]::Sort($b,[StringComparer]::Ordinal)
    if (($a -join "`n") -cne ($b -join "`n")) { Write-Warning "CSV mismatch on run $i. Java $($a.Length) vs Rust $($b.Length)"; $mismatch=$true; continue }
    Write-Host "Run $i matched all $($a.Length) CSV rows"
}
$rows | Export-Csv -LiteralPath "$work/runs.csv"
$rows | Format-Table
if ($mismatch) {throw "One or more CSV comparisons failed. Inspect $work"}



