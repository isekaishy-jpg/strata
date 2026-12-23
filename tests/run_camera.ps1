# Strata Camera 1 — Independent Verification Runner
param([switch]$Quick)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $env:STRATA_HOME = (Get-Location).Path
    $compiler = Join-Path $env:STRATA_HOME 'target/release/strata.exe'
    if (-not (Test-Path $compiler)) { throw "Compiler not found: $compiler" }

    Write-Host "=== Compiler Version ==="
    & $compiler --version

    Write-Host "`n=== The tests, release and debug ==="
    & $compiler test kit/strata.toml --profile camera --no-cache
    if ($LASTEXITCODE -ne 0) { throw "Failed: the camera tests" }

    if (-not $Quick) {
        Write-Host "`n=== The physics tests, release and debug ==="
        & $compiler test kit/strata.toml --profile physics --no-cache
        if ($LASTEXITCODE -ne 0) { throw "Failed: the physics tests" }

        Write-Host "`n=== Running Strata Rails Memory Interpreter (--memory --test) ==="
        foreach ($rs in @('kit/tests/camera_synthetic.str', 'kit/tests/camera_clearance.str')) {
            Write-Host "--- rails --memory --test $rs ---"
            & $compiler rails --memory --test $rs
            if ($LASTEXITCODE -ne 0) { throw "Rails memory check failed: $rs" }
        }
    }

    Write-Host "`n=== Running Minimal Public Consumer (examples/camera_min.str) ==="
    $minOut = & $compiler run examples/camera_min.str 2>&1
    $minOut | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0 -or (($minOut -join "`n") -notmatch 'CAMERA_MIN_OK')) {
        throw "Minimal consumer failed!"
    }

    New-Item -ItemType Directory -Force -Path 'examples/out/camera' | Out-Null

    Write-Host "`n=== Building & Verifying Standalone Camera Lab (examples/camera_lab.str) ==="
    & $compiler build examples/camera_lab.str -o examples/out/camera/camera_lab.exe
    if ($LASTEXITCODE -ne 0) { throw "Failed to build camera_lab.exe" }

    $expOut = .\examples\out\camera\camera_lab.exe --export 2>&1
    $expOut | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0 -or (($expOut -join "`n") -notmatch 'CAMERA_EXPORT_OK')) {
        throw "camera_lab --export failed!"
    }

    $smkOut = .\examples\out\camera\camera_lab.exe --smoke 2>&1
    $smkOut | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0 -or (($smkOut -join "`n") -notmatch 'CAMERA_LAB_SMOKE_OK')) {
        throw "camera_lab --smoke failed!"
    }

    if (-not $Quick) {
        Write-Host "`n=== Building & Running Release Benchmarks (examples/camera_bench.str) ==="
        & $compiler build examples/camera_bench.str -o examples/out/camera/camera_bench.exe
        if ($LASTEXITCODE -ne 0) { throw "Failed to build camera_bench.exe" }
        .\examples\out\camera\camera_bench.exe
        if ($LASTEXITCODE -ne 0) { throw "camera_bench.exe failed!" }
    }

    Write-Host "`n=== Verifying Generated Camera Artifacts ==="
    $artifacts = @(
        'examples/out/camera/camera_lab.exe',
        'examples/out/camera/trace_synthetic.csv',
        'examples/out/camera/trace_pogo.csv',
        'examples/out/camera/plot_synthetic.png',
        'examples/out/camera/plot_pogo.png',
        'examples/out/camera/lab_frame.png'
    )
    foreach ($a in $artifacts) {
        if (-not (Test-Path $a)) { throw "Missing artifact: $a" }
        $len = (Get-Item $a).Length
        if ($len -le 0) { throw "Empty artifact: $a" }
        Write-Host ("  OK  {0,-42} ({1,10:N0} bytes)" -f $a, $len)
    }

    Write-Host "`nALL CAMERA 1 VERIFICATION CHECKS PASSED."
} finally {
    Pop-Location
}
