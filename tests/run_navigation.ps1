# Strata Navigation 1 — End-to-End Verification Runner
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $env:STRATA_HOME = $root
    $compiler = Join-Path $root 'target/release/strata.exe'
    if (-not (Test-Path $compiler)) { throw "Compiler not found: $compiler" }

    Write-Host "=== Compiler Version ==="
    & $compiler --version

    $suites = @(
        'tests/nav_m01_types.str',
        'tests/nav_m02_raster.str',
        'tests/nav_m03_clearance.str',
        'tests/nav_m04_mesh.str',
        'tests/nav_m05_query.str',
        'tests/nav_m06_plan.str',
        'tests/nav_m07_dynamic.str',
        'tests/nav_m08_links.str',
        'tests/nav_m09_follow.str',
        'tests/nav_m10_crowd.str',
        'tests/nav_m11_field.str',
        'tests/nav_m12_bake.str'
    )

    Write-Host "`n=== Running $($suites.Count) Navigation Test Suites (Release & Debug) ==="
    foreach ($s in $suites) {
        Write-Host "--- $s (release) ---"
        & $compiler test $s
        if ($LASTEXITCODE -ne 0) { throw "Failed release: $s" }
        Write-Host "--- $s (--debug) ---"
        & $compiler test $s --debug
        if ($LASTEXITCODE -ne 0) { throw "Failed debug: $s" }
    }

    $outDir = Join-Path $root 'examples/out/nav'
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null

    Write-Host "`n=== Running External Consumer ==="
    & $compiler run examples/nav_consumer.str
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_consumer.str" }

    Write-Host "`n=== Building & Verifying nav_tool.exe (CLI Round-Trip & Error Paths) ==="
    $tool = Join-Path $outDir 'nav_tool.exe'
    & $compiler build examples/nav_tool.str -o $tool
    if ($LASTEXITCODE -ne 0) { throw "Failed build nav_tool.str" }

    $geoPath = Join-Path $outDir 'yard_fixture.navgeo'
    @"
# Freight tiny yard external geometry fixture
box -4 -0.2 0 12 0 8 1
box 3 0 0 5 2.2 5 0
box -4 2.8 0 12 3 8 7
"@ | Set-Content -Path $geoPath -Encoding ASCII

    $snavPath = Join-Path $outDir 'yard_fixture.snav'
    & $tool bake $geoPath $snavPath
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool bake" }
    & $tool validate $snavPath
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool validate" }
    & $tool inspect $snavPath
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool inspect" }
    & $tool dump $snavPath
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool dump" }
    & $tool query $snavPath -2 0 2 10 0 2
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool query" }
    & $tool benchmark $snavPath
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_tool benchmark" }

    # Verify corrupt input returns nonzero exit code
    $badPath = Join-Path $outDir 'corrupt.snav'
    [System.IO.File]::WriteAllBytes($badPath, [byte[]]@(0x53, 0x4E, 0x41, 0x56, 0xFF))
    & $tool validate $badPath
    if ($LASTEXITCODE -eq 0) { throw "Corrupt .snav must fail with nonzero exit code!" }
    Write-Host "  OK  corrupt .snav rejected with exit code $LASTEXITCODE"

    Write-Host "`n=== Building & Running NavLab.exe (--headless & --smoke) ==="
    $lab = Join-Path $outDir 'NavLab.exe'
    & $compiler build examples/nav_lab.str -o $lab
    if ($LASTEXITCODE -ne 0) { throw "Failed build nav_lab.str" }
    & $lab --headless
    if ($LASTEXITCODE -ne 0) { throw "Failed NavLab --headless" }
    & $lab --smoke
    if ($LASTEXITCODE -ne 0) { throw "Failed NavLab --smoke" }

    Write-Host "`n=== Building & Running Release Benchmarks ==="
    $bench = Join-Path $outDir 'nav_bench.exe'
    & $compiler build examples/nav_bench.str -o $bench
    if ($LASTEXITCODE -ne 0) { throw "Failed build nav_bench.str" }
    & $bench
    if ($LASTEXITCODE -ne 0) { throw "Failed nav_bench.exe" }

    Write-Host "`n=== Verifying Output Artifacts ==="
    $artifacts = @(
        'examples/out/nav/nav_tool.exe',
        'examples/out/nav/NavLab.exe',
        'examples/out/nav/nav_bench.exe',
        'examples/out/nav/yard_fixture.navgeo',
        'examples/out/nav/yard_fixture.snav',
        'examples/out/nav/nav_overview.png',
        'examples/out/nav/nav_underpass.png',
        'examples/out/nav/nav_blocked.png',
        'examples/out/nav/nav_lift.png',
        'examples/out/nav/nav_contact_sheet.png'
    )
    foreach ($a in $artifacts) {
        $p = Join-Path $root $a
        if (-not (Test-Path $p)) { throw "Missing artifact: $a" }
        $len = (Get-Item $p).Length
        if ($len -le 0) { throw "Empty artifact: $a" }
        Write-Host ("  OK  {0,-42} ({1,9:N0} bytes)" -f $a, $len)
    }

    Write-Host "`nALL NAVIGATION 1 VERIFICATION CHECKS PASSED."
} finally {
    Pop-Location
}
