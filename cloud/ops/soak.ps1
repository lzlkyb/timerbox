param(
    [ValidateRange(1, 2147483647)][int]$Seconds = 10,
    [ValidateRange(1, 2147483647)][int]$IntervalSeconds = 2
)

$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '../Cargo.toml'
$previousSeconds = $env:TIMERBOX_SOAK_SECONDS
$previousInterval = $env:TIMERBOX_SOAK_INTERVAL
$finished = $false
try {
    $env:TIMERBOX_SOAK_SECONDS = $Seconds
    $env:TIMERBOX_SOAK_INTERVAL = $IntervalSeconds
    cargo test --frozen --manifest-path $manifest --lib executor::burst_tests::local_soak -- --exact --ignored --nocapture |
        ForEach-Object {
            $line = $_
            if ($line -match 'soak (start|batch) pid=(\d+)') {
                # Sample the test process, not cargo or the invoking shell.
                $worker = Get-Process -Id $Matches[2] -ErrorAction SilentlyContinue
                if ($worker) {
                    $line += ' rss_mib={0:F2} private_mib={1:F2}' -f ($worker.WorkingSet64 / 1MB), ($worker.PrivateMemorySize64 / 1MB)
                }
            }
            if ($line -match 'soak final pid=') { $finished = $true }
            $line
        }
    if ($LASTEXITCODE -ne 0 -or !$finished) { throw 'TimerBox soak failed or missing final report' }
} finally {
    $env:TIMERBOX_SOAK_SECONDS = $previousSeconds
    $env:TIMERBOX_SOAK_INTERVAL = $previousInterval
}
