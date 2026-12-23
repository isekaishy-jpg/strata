# kit.jobs runner (Jobs 2). Every step is bounded; the summary is a pass/fail matrix.
#
#   powershell -File tests/run_jobs.ps1 -Mode Quick    jobs + std.sync/chan/atomic suites (release + debug, uncached),
#                                                      both examples in both builds, 20 seeded trials (the short CI mode)
#   powershell -File tests/run_jobs.ps1 -Mode Full     Quick + 3 repeat rounds + 100 seeded trials + 1 million jobs
#   powershell -File tests/run_jobs.ps1 -Mode Bench    the benchmark matrix (kit/tests/jobs_bench.str), image baker x3,
#                                                      1 million jobs x3, and the Strata3D bench when -EnginePath is given
#   powershell -File tests/run_jobs.ps1 -Mode Soak     seeded trials + million rounds for -Minutes (default 10)
#
# No machine paths: the compiler is this checkout's target/release/strata.exe; the engine is taken
# from -EnginePath or $env:STRATA3D_HOME and is skipped (reported SKIP) when neither is set.
param(
    [ValidateSet('Quick', 'Full', 'Bench', 'Soak')]
    [string]$Mode = 'Quick',
    [int]$Minutes = 10,
    [string]$EnginePath = $env:STRATA3D_HOME
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
$results = New-Object System.Collections.Generic.List[object]
try {
    $compiler = Join-Path $root 'target/release/strata.exe'
    if (-not (Test-Path $compiler)) { throw "Compiler not found: $compiler" }
    Write-Host "=== kit.jobs runner: $Mode ==="
    & $compiler --version
    Write-Host ("CPUs: {0}" -f [Environment]::ProcessorCount)

    function Add-Result([string]$name, [bool]$ok, [double]$secs, [string]$note, [bool]$skipped = $false) {
        $label = if ($skipped) { 'SKIP' } elseif ($ok) { 'PASS' } else { 'FAIL' }
        $results.Add([pscustomobject]@{ Step = $name; Result = $label; Seconds = [math]::Round($secs, 1); Note = $note })
        if (-not $ok) { Write-Host "  FAIL $name $note" -ForegroundColor Red }
    }

    function Invoke-Step([string]$name, [string[]]$cmdArgs, [string]$mustMatch) {
        # Here a line on stderr, such as the name of the file being tested, is no failure.
        $ErrorActionPreference = 'Continue'
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $out = & $compiler @cmdArgs 2>&1
        $code = $LASTEXITCODE
        $sw.Stop()
        $text = ($out | ForEach-Object { "$_" }) -join "`n"
        # case-sensitive: the test runner's failure marker is "... FAILED"; "failed=0" is not a failure
        $ok = ($code -eq 0) -and ($text -cnotmatch '\.\.\. FAILED') -and ((-not $mustMatch) -or ($text -cmatch $mustMatch))
        $note = ''
        $last = $out | Where-Object { "$_" -match 'test\(s\) passed|TRIALS|MILLION|SOAK|all checks hold|passed, |failed' } | Select-Object -Last 1
        if ($last) { $note = "$last" }
        if (-not $ok) { $out | Select-Object -Last 25 | ForEach-Object { Write-Host "    $_" } }
        Add-Result $name $ok $sw.Elapsed.TotalSeconds $note
        return $text
    }

    $stdSuites = @('std/sync.str', 'std/chan.str', 'std/atomic.str')

    if ($Mode -eq 'Quick' -or $Mode -eq 'Full') {
        $rounds = if ($Mode -eq 'Full') { 4 } else { 1 }
        foreach ($r in 1..$rounds) {
            Invoke-Step "kit.jobs tests (round $r)" @('test', 'kit/strata.toml', '--profile', 'jobs', '--no-cache') 'test\(s\) passed' | Out-Null
        }
        foreach ($s in $stdSuites) {
            Invoke-Step "$s" @('test', $s, '--both', '--no-cache', '--timeout', '180') 'test\(s\) passed' | Out-Null
        }
        Invoke-Step 'example jobs_basic (release)' @('run', 'examples/jobs_basic.str') 'shutdown complete: true' | Out-Null
        Invoke-Step 'example jobs_basic (debug)' @('run', 'examples/jobs_basic.str', '--debug') 'shutdown complete: true' | Out-Null
        Invoke-Step 'example jobs_image_baker (release)' @('run', 'examples/jobs_image_baker.str') 'all checks hold' | Out-Null
        Invoke-Step 'example jobs_image_baker (debug)' @('run', 'examples/jobs_image_baker.str', '--debug') 'all checks hold' | Out-Null
        $n = if ($Mode -eq 'Full') { 100 } else { 20 }
        Invoke-Step "seeded trials x$n" @('run', 'kit/tests/jobs_soak.str', '--', 'trials', "$n") 'failed=0' | Out-Null
        if ($Mode -eq 'Full') {
            Invoke-Step 'one million jobs' @('run', 'kit/tests/jobs_soak.str', '--', 'million') 'MILLION' | Out-Null
        }
    }

    if ($Mode -eq 'Bench') {
        $t = Invoke-Step 'benchmark matrix' @('run', 'kit/tests/jobs_bench.str') 'BENCH_DONE'
        ($t -split "`n") | Where-Object { $_ -match '^BENCH' } | ForEach-Object { Write-Host "    $_" }
        foreach ($i in 1..3) {
            $t = Invoke-Step "image baker run $i" @('run', 'examples/jobs_image_baker.str') 'all checks hold'
            ($t -split "`n") | Where-Object { $_ -match 'frames|stale|class|identical' } | ForEach-Object { Write-Host "    $_" }
        }
        foreach ($i in 1..3) {
            $t = Invoke-Step "one million jobs run $i" @('run', 'kit/tests/jobs_soak.str', '--', 'million') 'MILLION'
            ($t -split "`n") | Where-Object { $_ -match 'MILLION' } | ForEach-Object { Write-Host "    $_" }
        }
        if ($EnginePath -and (Test-Path (Join-Path $EnginePath 'jobs.ps1'))) {
            Write-Host "`n--- Strata3D trial bench ---"
            $sw = [System.Diagnostics.Stopwatch]::StartNew()
            powershell -ExecutionPolicy Bypass -File (Join-Path $EnginePath 'jobs.ps1') bench
            Add-Result 'Strata3D jobs.ps1 bench' ($LASTEXITCODE -eq 0) $sw.Elapsed.TotalSeconds ''
        } else {
            Add-Result 'Strata3D jobs.ps1 bench' $true 0 'no -EnginePath / STRATA3D_HOME' $true
        }
    }

    if ($Mode -eq 'Soak') {
        Invoke-Step "soak $Minutes min" @('run', 'kit/tests/jobs_soak.str', '--', 'soak', "$Minutes") 'failed=0' | Out-Null
    }
}
finally {
    Pop-Location
    Write-Host "`n=== Matrix ==="
    $results | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
    $bad = @($results | Where-Object { $_.Result -eq 'FAIL' }).Count
    Write-Host ("{0} steps, {1} failed" -f $results.Count, $bad)
    if ($bad -gt 0) { exit 1 }
}
