#Requires -Version 7
param(
    [Parameter(Mandatory)][string]$Jar,
    [Parameter(Mandatory,ParameterSetName="World")][string]$World,
    [Parameter(Mandatory,ParameterSetName="Change")][ValidateSet("Timestamp","Script","Counters","Sites")][string]$ChangeFixture,
    [Parameter(ParameterSetName="Change")][ValidateRange(1,12)][int]$Side=4,
    [string]$Rust = "$PSScriptRoot/../target/release/mca-selector.exe",
    [string]$BaselineRust,
    [Parameter(ParameterSetName="World")][string]$Query = 'InhabitedTime < 1200',
    [Parameter(ParameterSetName="World")][ValidateNotNullOrEmpty()][string]$FirstQuery,
    [Parameter(ParameterSetName="World")][string]$QuerySelection,
    [Parameter(ParameterSetName="World")][switch]$ReuseQueryCache,
    [Parameter(ParameterSetName="World")][string]$RenderBeforeQuery,
    [Parameter(ParameterSetName="World")][string]$ImageSelection,
    [Parameter(ParameterSetName="World")][switch]$ActivityOverlay,
    [Parameter(ParameterSetName="World")]
    [ValidateSet('Surface','Layer','Caves','Opaque','Unshaded','NoAltitude')]
    [string]$ImageView='Surface',
    [Parameter(ParameterSetName="World")][ValidateRange(-64,319)][int]$RenderHeight,
    [Parameter(ParameterSetName="World")][string]$ExportSelection,
    [string]$JavaFxModulePath,
    [int]$Threads = 1,
    [int]$WriteThreads = 4,
    [int]$Runs = 5,
    [ValidateRange(1, 86400)][int]$TimeoutSeconds = 60,
    [Parameter(ParameterSetName="World")][ValidateRange(0,128)][int]$Radius=0
)
$ErrorActionPreference='Stop'
if ($FirstQuery -and ($ReuseQueryCache -or $ImageSelection -or $ExportSelection -or $RenderBeforeQuery)) {
    throw 'FirstQuery pairs two selection queries with a fresh cache for each pair'
}
if ($RenderBeforeQuery -and ($ReuseQueryCache -or $ImageSelection -or $ExportSelection)) {
    throw 'RenderBeforeQuery pairs a fresh PNG export with a single selection query'
}
if ($ReuseQueryCache -and ($ImageSelection -or $ExportSelection)) {
    throw 'ReuseQueryCache applies only to selection queries'
}
if ($QuerySelection -and ($ImageSelection -or $ExportSelection)) {
    throw 'QuerySelection applies only to selection queries'
}
if ($PSBoundParameters.ContainsKey('Radius') -and ($ImageSelection -or $ExportSelection)) {
    throw 'Radius applies only to selection queries'
}
. "$PSScriptRoot/benchmark_process.ps1"
$work=New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("mca-bench-"+[guid]::NewGuid()))
$jarPath=(Resolve-Path -LiteralPath $Jar).Path
$rustPath=(Resolve-Path -LiteralPath $Rust).Path
if ($BaselineRust) {
    if ($ExportSelection) {throw 'BaselineRust supports selection queries, map images and generated field edits'}
    $baselinePath=(Resolve-Path -LiteralPath $BaselineRust).Path
    if (!$PSBoundParameters.ContainsKey('Runs')) { $Runs=6 }
    # Each program runs first, second and last twice per six measurements.
    $orders=@(
        @('Baseline','Rust','Java'), @('Baseline','Java','Rust'),
        @('Rust','Baseline','Java'), @('Rust','Java','Baseline'),
        @('Java','Baseline','Rust'), @('Java','Rust','Baseline')
    )
}
if ($ChangeFixture -eq 'Sites') {
    if ($PSBoundParameters.ContainsKey('Side')) {throw 'Sites uses a fixed 128-chunk sample'}
    $worldPath=Join-Path $work 'sites'
    python "$PSScriptRoot/benchmark_sites.py" generate $worldPath
    if ($LASTEXITCODE) {throw "Could not generate sites"}
} elseif ($ChangeFixture) {
    # The original editor changes files in place. Never accept a user world
    # for these modes. Generate a new corpus and clone it before each launch.
    $worldPath=Join-Path $work 'shuffled'
    & $rustPath -m fixture --side $Side -o "$work/input"
    if ($LASTEXITCODE) {throw "Could not generate test data"}
    python "$PSScriptRoot/shuffle_fixture.py" "$work/input" $worldPath
    if ($LASTEXITCODE) {throw "Could not shuffle test data"}
    $scriptPath=Join-Path $work 'increment.groovy'
    @'
import net.querz.mcaselector.io.mca.ChunkData;
void before() {}
void apply(ChunkData data) {
    data.region().getData().putLong("InhabitedTime", data.region().getData().getLong("InhabitedTime") + 1);
}
void after() {}
'@ | Set-Content -Encoding utf8 -LiteralPath $scriptPath
} else {
    $worldPath=(Resolve-Path -LiteralPath $World).Path
}
$hasHeight=$PSBoundParameters.ContainsKey('RenderHeight')
if (!$ImageSelection -and ($ActivityOverlay -or $hasHeight -or $PSBoundParameters.ContainsKey('ImageView'))) {
    throw "Image options require ImageSelection"
}
if ($ImageView -in 'Layer','Caves' -and !$hasHeight) {
    throw "Set RenderHeight explicitly for layer and cave comparisons"
}
if ($ImageSelection -and $ExportSelection) {throw "Choose one benchmark workload"}
if ($ChangeFixture) {
    $extension='world'
} elseif ($ExportSelection) {
    $selectionPath=(Resolve-Path -LiteralPath $ExportSelection).Path
    $extension='world'
} elseif ($ImageSelection) {
    $selectionPath=(Resolve-Path -LiteralPath $ImageSelection).Path
    $null=Get-Command ffmpeg,ffprobe -ErrorAction Stop
    $extension='png'
} else {
    if ($RenderBeforeQuery) {
        $null=Get-Command ffmpeg,ffprobe -ErrorAction Stop
        $mapSelection=(Resolve-Path -LiteralPath $RenderBeforeQuery).Path
    }
    if ($QuerySelection) { $selectionPath=(Resolve-Path -LiteralPath $QuerySelection).Path }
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
function Measure-SelectorRun([string]$program,[string]$output,[string]$renderCache,
                             [string]$filter=$Query,[string]$queryCache) {
    $info=[Diagnostics.ProcessStartInfo]::new()
    $info.UseShellExecute=$false
    $info.CreateNoWindow=$true
    $info.RedirectStandardOutput=$true
    $info.RedirectStandardError=$true
    $info.FileName=switch ($program) {
        'Java' { $javaPath }
        'Baseline' { $baselinePath }
        'Rust' { $rustPath }
    }
    if ($program -eq 'Java') {
        if (($ImageSelection -or $renderCache) -and $JavaFxModulePath) {
            foreach ($param in @('--module-path',$JavaFxModulePath,'--add-modules','javafx.controls,javafx.swing')) {
                $info.ArgumentList.Add($param)
            }
        }
        $info.ArgumentList.Add('-jar')
        $info.ArgumentList.Add($jarPath)
    }
    $outputFlag='--output'
    if ($ChangeFixture) {
        $source=if ($program -eq 'Java') { $output } else { "$output-input" }
        Copy-Item -LiteralPath $worldPath -Destination $source -Recurse
        $mode=@('--mode','change','--world',$source)
        if ($ChangeFixture -eq 'Timestamp') {
            $mode+=@('--fields','Timestamp=1710000000')
        } elseif ($ChangeFixture -eq 'Sites') {
            $mode+=@('--fields','ReplaceBlocks="cauldron=water_cauldron"')
        } elseif ($ChangeFixture -eq 'Counters') {
            $mode+=@('--fields','InhabitedTime=77777,LastUpdate=7654321')
        } else {
            $mode+=@('--script',$scriptPath)
        }
        if ($program -ne 'Java') { $mode+=@('--output',$output) }
    } elseif ($ExportSelection) {
        $mode=@('--mode','export','--selection',$selectionPath)
        $outputFlag='--output-world'
    } elseif ($renderCache) {
        $cache=New-Item -ItemType Directory -Path $renderCache
        $info.Environment['LOCALAPPDATA']=$cache.FullName
        $info.Environment['APPDATA']=$cache.FullName
        $mode=@('--mode','image','--selection',$mapSelection)
    } elseif ($ImageSelection) {
        # Isolate any application caches from earlier measurements.
        $cache=New-Item -ItemType Directory -Path "$output-cache"
        $info.Environment['LOCALAPPDATA']=$cache.FullName
        $info.Environment['APPDATA']=$cache.FullName
        $mode=@('--mode','image','--selection',$selectionPath)
        if ($hasHeight) { $mode+=@('--render-height',"$RenderHeight") }
        switch ($ImageView) {
            'Layer'      { $mode+='--render-layer-only' }
            'Caves'      { $mode+='--render-caves' }
            'Opaque'     { $mode+=@('--render-water-shade','false') }
            'Unshaded'   { $mode+=@('--render-shade','false') }
            'NoAltitude' { $mode+=@('--render-height-shade','false') }
        }
        if ($ActivityOverlay) {
            $mode+=@('--overlay-type','InhabitedTime','--overlay-min-value','0','--overlay-max-value','12000')
        }
    } else {
        # Single searches use a fresh cache. A pair shares one directory
        # for that program and round. Repeated searches keep it across rounds.
        $cacheDir=if ($queryCache) { $queryCache }
            elseif ($ReuseQueryCache) { "$work/$program-cache" }
            else { "$output-cache" }
        $cache=New-Item -ItemType Directory -Path $cacheDir -Force
        $info.Environment['LOCALAPPDATA']=$cache.FullName
        $info.Environment['APPDATA']=$cache.FullName
        $mode=@('--mode','select','--query',$filter)
        if ($QuerySelection) { $mode+=@('--selection',$selectionPath) }
        if ($Radius) { $mode+=@('--radius',"$Radius") }
    }
    if (!$ChangeFixture) { $mode+=@('--world',$worldPath,$outputFlag,$output) }
    # Use the requested limits in every mode, including selection and
    # image export. Java limits its default writer count to the processor count.
    foreach ($param in ($mode+@('--process-threads',"$Threads",'--write-threads',"$WriteThreads"))) {
        $info.ArgumentList.Add($param)
    }
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $p=[Diagnostics.Process]::Start($info)
    try {
        $stdout=$p.StandardOutput.ReadToEndAsync()
        $stderr=$p.StandardError.ReadToEndAsync()
        $peak=Wait-SelectorBenchmark -Process $p -Timer $timer -TimeoutSeconds $TimeoutSeconds
        if ($p.ExitCode -or !(Test-Path -LiteralPath $output)) {
            $code = '{0} (0x{0:X8})' -f $p.ExitCode
            $reason = if ($p.ExitCode) { "exited with code $code" } else { "created no output at $output" }
            throw "$program $reason`n$($stderr.Result)$($stdout.Result)"
        }
        $row=[ordered]@{
            Program=$program
            Milliseconds=[math]::Round($timer.Elapsed.TotalMilliseconds,2)
            PeakMiB=[math]::Round($peak/1MB,2)
        }
        if ($IsWindows) {
            $io=[McaSelector.Benchmark]::ReadCounters($p.SafeHandle)
            $row.ReadOps=$io.ReadOperationCount
            $row.ReadMiB=[math]::Round($io.ReadTransferCount/1MB,2)
        }
        [PSCustomObject]$row
    } finally { $p.Dispose() }
}
$rows=foreach ($i in 0..$Runs) {
    $order=if ($BaselineRust) {
        $orders[[Math]::Max(0, $i-1) % $orders.Length]
    } elseif ($i%2) {@('Rust','Java')} else {@('Java','Rust')}
    foreach ($program in $order) {
        if ($RenderBeforeQuery) {
            # Each pair shares only its own cache. The two process launches
            # have separate timers and never share in-memory filter columns.
            $render=Measure-SelectorRun $program "$work/$program-$i.png" "$work/$program-$i.csv-cache"
            $render | Add-Member -NotePropertyName Run -NotePropertyValue $i
            $render | Export-Csv -LiteralPath "$work/render.csv" -Append
        }
        if ($FirstQuery) {
            $first=Measure-SelectorRun $program "$work/$program-$i.first.csv" -filter $FirstQuery -queryCache "$work/$program-$i.csv-cache"
            $first | Add-Member -NotePropertyName Run -NotePropertyValue $i
            $first | Export-Csv -LiteralPath "$work/first.csv" -Append
        }
        $result=Measure-SelectorRun $program "$work/$program-$i.$extension"
        # Keep each sample linked to its verified output even after sorting the CSV.
        $result | Add-Member -NotePropertyName Run -NotePropertyValue $i
        if ($FirstQuery) {
            $total=[math]::Round($first.Milliseconds + $result.Milliseconds, 2)
            $result | Add-Member -NotePropertyName PairMilliseconds -NotePropertyValue $total
        }
        if ($i) { $result } else { $result | Export-Csv -LiteralPath "$work/warmup.csv" -Append }
    }
    if ($ChangeFixture) {
        $builds=if ($BaselineRust) { @('Rust','Baseline') } else { @('Rust') }
        foreach ($build in $builds) {
            python "$PSScriptRoot/verify_change_benchmark.py" $ChangeFixture $worldPath "$work/Java-$i.world" "$work/$build-$i.world" "$work/$build-$i.world-input" "$i ($build)" | ForEach-Object { Write-Host $_ }
            if ($LASTEXITCODE) {throw "Change mismatch for $build on run $i"}
        }
        continue
    }
    if ($ExportSelection) {
        $a=@(Get-WorldFiles "$work/Java-$i.world")
        $b=@(Get-WorldFiles "$work/Rust-$i.world")
        if (!$a.Count -or ($a -join "`n") -cne ($b -join "`n")) {throw "Export mismatch on run $i"}
        Write-Host "Run $i matched all $($a.Count) files byte for byte"
        continue
    }
    if ($ImageSelection -or $RenderBeforeQuery) {
        $a=Get-MapDigest "$work/Java-$i.png"
        $builds=if ($BaselineRust) { @('Rust','Baseline') } else { @('Rust') }
        foreach ($build in $builds) {
            $b=Get-MapDigest "$work/$build-$i.png"
            if ($a -cne $b) { throw "Pixel mismatch on run $i. Java $a vs $build $b" }
        }
        Write-Host "Run $i matched $a"
        if ($ImageSelection) { continue }
    }
    $suffixes=if ($FirstQuery) { @('first.csv','csv') } else { @('csv') }
    foreach ($suffix in $suffixes) {
        $a=[IO.File]::ReadAllLines("$work/Java-$i.$suffix")
        [Array]::Sort($a,[StringComparer]::Ordinal)
        $builds=if ($BaselineRust) { @('Rust','Baseline') } else { @('Rust') }
        $matched=$true
        foreach ($build in $builds) {
            $b=[IO.File]::ReadAllLines("$work/$build-$i.$suffix")
            [Array]::Sort($b,[StringComparer]::Ordinal)
            if (($a -join "`n") -cne ($b -join "`n")) {
                Write-Warning "CSV mismatch on run $i ($suffix). Java $($a.Length) vs $build $($b.Length)"
                $mismatch=$true
                $matched=$false
            }
        }
        if ($matched) { Write-Host "Run $i matched all $($a.Length) CSV rows ($suffix)" }
    }
}
$rows | Export-Csv -LiteralPath "$work/runs.csv"
$rows | Format-Table
if ($mismatch) {throw "One or more CSV comparisons failed. Inspect $work"}



