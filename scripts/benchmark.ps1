#Requires -Version 7
param(
    [Parameter(Mandatory)][string]$Jar,
    [Parameter(Mandatory)][string]$World,
    [string]$Rust = "$PSScriptRoot/../target/release/mca-selector.exe",
    [string]$Query = 'InhabitedTime < 1200',
    [string]$ImageSelection,
    [string]$ExportSelection,
    [string]$JavaFxModulePath,
    [int]$Threads = 1,
    [int]$WriteThreads = 4,
    [int]$Runs = 5,
    [ValidateRange(1, 86400)][int]$TimeoutSeconds = 60
)
$ErrorActionPreference='Stop'
$work=New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("mca-bench-"+[guid]::NewGuid()))
$worldPath=(Resolve-Path -LiteralPath $World).Path
$jarPath=(Resolve-Path -LiteralPath $Jar).Path
$rustPath=(Resolve-Path -LiteralPath $Rust).Path
if ($ImageSelection -and $ExportSelection) {throw "Choose one benchmark workload"}
if ($ExportSelection) {
    $selectionPath=(Resolve-Path -LiteralPath $ExportSelection).Path
    $extension='world'
} elseif ($ImageSelection) {
    $selectionPath=(Resolve-Path -LiteralPath $ImageSelection).Path
    $null=Get-Command ffmpeg,ffprobe -ErrorAction Stop
    $extension='png'
} else {
    $extension='csv'
}
function Get-WorldFiles([string]$directory) {
    $path=(Resolve-Path -LiteralPath $directory).Path
    foreach ($file in (Get-ChildItem -LiteralPath $path -Recurse -File | Sort-Object FullName)) {
        $relative=[IO.Path]::GetRelativePath($path,$file.FullName)
        "$relative $((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash)"
    }
}
function Get-MapDigest([string]$file) {
    $metadata=ffprobe -v error -show_entries stream=width,height -of csv $file
    if ($LASTEXITCODE) {throw "Invalid PNG $file"}
    $digest=ffmpeg -v error -i $file -pix_fmt rgba -f hash -hash sha256 -
    if ($LASTEXITCODE) {throw "Failed to decode $file"}
    "$metadata $digest"
}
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
        if ($ImageSelection -and $JavaFxModulePath) {
            foreach ($param in @('--module-path',$JavaFxModulePath,'--add-modules','javafx.controls,javafx.swing')) {
                $info.ArgumentList.Add($param)
            }
        }
        $info.ArgumentList.Add('-jar')
        $info.ArgumentList.Add($jarPath)
    }
    $outputFlag='--output'
    if ($ExportSelection) {
        $mode=@('--mode','export','--selection',$selectionPath,'--write-threads',"$WriteThreads")
        $outputFlag='--output-world'
    } elseif ($ImageSelection) {
        # Isolate any application caches from earlier measurements.
        $cache=New-Item -ItemType Directory -Path "$output-cache"
        $info.Environment['LOCALAPPDATA']=$cache.FullName
        $info.Environment['APPDATA']=$cache.FullName
        $mode=@('--mode','image','--selection',$selectionPath)
    } else {
        $mode=@('--mode','select','--query',$Query)
    }
    foreach ($param in ($mode+@('--world',$worldPath,$outputFlag,$output,'--process-threads',"$Threads"))) {
        $info.ArgumentList.Add($param)
    }
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $p=[Diagnostics.Process]::Start($info)
    $stdout=$p.StandardOutput.ReadToEndAsync()
    $stderr=$p.StandardError.ReadToEndAsync()
    [long]$peak=0
    while (!$p.WaitForExit(5)) {
        if ($timer.Elapsed.TotalSeconds -gt $TimeoutSeconds) {
            $p.Kill()
            $p.WaitForExit()
            throw "Benchmark timeout for $program after $TimeoutSeconds seconds"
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
        $result=Measure-SelectorRun $program "$work/$program-$i.$extension"
        if ($i) { $result }
    }
    if ($ExportSelection) {
        $a=@(Get-WorldFiles "$work/Java-$i.world")
        $b=@(Get-WorldFiles "$work/Rust-$i.world")
        if (!$a.Count -or ($a -join "`n") -cne ($b -join "`n")) {throw "Export mismatch on run $i"}
        Write-Host "Run $i matched all $($a.Count) files byte for byte"
        continue
    }
    if ($ImageSelection) {
        $a=Get-MapDigest "$work/Java-$i.png"
        $b=Get-MapDigest "$work/Rust-$i.png"
        if ($a -cne $b) { throw "Pixel mismatch on run $i. Java $a vs Rust $b" }
        Write-Host "Run $i matched $a"
        continue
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



