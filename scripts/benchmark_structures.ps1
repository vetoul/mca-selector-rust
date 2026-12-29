#Requires -Version 7
param(
    [ValidateRange(1,100)][int]$Runs=7,
    [ValidateRange(1,128)][int]$Threads=32,
    [switch]$Sparse
)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/benchmark_process.ps1"
$messages = cargo test --no-run --release --locked --no-default-features --lib --message-format=json-render-diagnostics
if ($LASTEXITCODE) { throw 'Failed to build the graph benchmark' }
$artifacts = @($messages | ConvertFrom-Json | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'mca_selector' -and $_.executable
})
if ($artifacts.Count -ne 1) { throw 'Expected one library test executable' }

function Measure-StructureExpansion([bool]$Prior) {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $artifacts[0].executable
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.Environment['RAYON_NUM_THREADS'] = "$Threads"
    if ($Sparse) { $info.Environment['MCA_SPARSE_GRAPH'] = '1' }
    else { $null = $info.Environment.Remove('MCA_SPARSE_GRAPH') }
    if ($Prior) { $info.Environment['MCA_OLD_GRAPH'] = '1' }
    else { $null = $info.Environment.Remove('MCA_OLD_GRAPH') }
    foreach ($item in 'time_connected_structures','--ignored','--nocapture') {
        $info.ArgumentList.Add($item)
    }

    $process = [Diagnostics.Process]::Start($info)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $peak = Wait-SelectorBenchmark -Process $process
        $result = $output.GetAwaiter().GetResult()
        if ($process.ExitCode -or $result -notmatch 'elapsed=([0-9.]+) ms' -or !$peak) {
            $code = '{0} (0x{0:X8})' -f $process.ExitCode
            throw "Invalid graph measurement with exit code $code`n$result"
        }
        [pscustomobject]@{
            Graph = if ($Prior) { 'Sorted' } else { 'Adaptive' }
            Milliseconds = [double]$Matches[1]
            PeakMiB = [math]::Round($peak/1MB,2)
        }
    } finally {
        $process.Dispose()
    }
}

for ($i=0; $i -le $Runs; $i++) {
    $first = ($i % 2 -eq 0)
    foreach ($prior in $first, (!$first)) {
        $measurement = Measure-StructureExpansion $prior
        if ($i) { $measurement }
    }
}
