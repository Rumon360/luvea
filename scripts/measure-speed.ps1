# Downloads a file from a local server and reports speed, CPU and memory.
# Usage: scripts\measure-speed.ps1 [-Megabytes 2048] [-Connections 8]
param([int]$Megabytes = 2048, [int]$Connections = 8, [int]$Runs = 3)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$work = Join-Path $root 'target\measure'
Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $work | Out-Null

cargo build --release --quiet -p zipline-cli -p zipline-testserver --bins --examples
$server = Start-Process "$root\target\release\examples\serve.exe" $Megabytes -PassThru -WindowStyle Hidden -RedirectStandardOutput "$work\url.txt"
try {
    while (-not (Get-Content "$work\url.txt" -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 100 }
    $url = (Get-Content "$work\url.txt").Trim()
    foreach ($run in 1..$Runs) {
        $dir = Join-Path $work "run$run"
        $cli = Start-Process "$root\target\release\zipline-cli.exe" "get $url --dir `"$dir`" --data `"$dir\data`" --connections $Connections" -PassThru -WindowStyle Hidden
        $null = $cli.Handle
        $peak = 0
        while (-not $cli.HasExited) {
            try { $cli.Refresh(); $peak = [Math]::Max($peak, $cli.PeakWorkingSet64) } catch {}
            Start-Sleep -Milliseconds 20
        }
        $seconds = ($cli.ExitTime - $cli.StartTime).TotalSeconds
        '{0}: exit {1}, {2:n2} s, {3:n1} Gbit/s, {4:n2} CPU cores, {5:n0} MB peak memory' -f $run, $cli.ExitCode, $seconds,
            ($Megabytes * 1MB * 8 / 1e9 / $seconds), ($cli.TotalProcessorTime.TotalSeconds / $seconds), ($peak / 1MB)
        Remove-Item $dir -Recurse -Force
    }
} finally {
    Stop-Process $server
}
