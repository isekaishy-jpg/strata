# Strata Animation 1 — End-to-End Verification Runner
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
        'tests/anim_math.str',
        'tests/anim_clip.str',
        'tests/anim_player.str',
        'tests/anim_rig.str',
        'tests/anim_skin.str',
        'tests/anim_blend.str',
        'tests/anim_root.str',
        'tests/anim_ik.str',
        'tests/anim_interchange.str',
        'tests/anim_bake.str',
        'tests/anim_stress.str'
    )

    Write-Host "`n=== Running $($suites.Count) Test Suites (Release & Debug) ==="
    foreach ($s in $suites) {
        Write-Host "--- $s (release) ---"
        & $compiler test $s
        if ($LASTEXITCODE -ne 0) { throw "Failed release: $s" }
        Write-Host "--- $s (--debug) ---"
        & $compiler test $s --debug
        if ($LASTEXITCODE -ne 0) { throw "Failed debug: $s" }
    }

    New-Item -ItemType Directory -Force -Path (Join-Path $root 'examples/out/anim') | Out-Null

    Write-Host "`n=== Running Standalone Examples ==="
    & $compiler run examples/anim_panel.str
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_panel.str" }

    & $compiler run examples/anim_consumer.str
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_consumer.str" }

    Write-Host "`n=== Building & Verifying anim_tool.exe (including path with spaces) ==="
    $tool = Join-Path $root 'examples/out/anim/anim_tool.exe'
    & $compiler build examples/anim_tool.str -o $tool
    if ($LASTEXITCODE -ne 0) { throw "Failed build anim_tool.str" }

    $spaceDir = Join-Path $root 'examples/out/anim/path with spaces'
    New-Item -ItemType Directory -Force -Path $spaceDir | Out-Null
    $rawPath = Join-Path $spaceDir 'crane raw.sanim'
    $redPath = Join-Path $spaceDir 'crane red.sanim'
    & $tool bake $rawPath
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool bake" }
    & $tool bake $redPath --reduce
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool bake --reduce" }
    & $tool validate $rawPath
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool validate" }
    & $tool inspect $redPath
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool inspect" }
    & $tool sample $redPath 1.0
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool sample" }
    & $tool compare $rawPath $redPath
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_tool compare" }

    Write-Host "`n=== Building & Running AnimLab.exe (--headless & --smoke) ==="
    $lab = Join-Path $root 'examples/out/anim/AnimLab.exe'
    & $compiler build examples/anim_lab.str -o $lab
    if ($LASTEXITCODE -ne 0) { throw "Failed build anim_lab.str" }

    & $lab --headless
    if ($LASTEXITCODE -ne 0) { throw "Failed AnimLab --headless" }
    & $lab --smoke
    if ($LASTEXITCODE -ne 0) { throw "Failed AnimLab --smoke" }

    Write-Host "`n=== Running Release Benchmarks ==="
    $bench = Join-Path $root 'examples/out/anim/anim_bench.exe'
    & $compiler build examples/anim_bench.str -o $bench
    if ($LASTEXITCODE -ne 0) { throw "Failed build anim_bench.str" }
    & $bench
    if ($LASTEXITCODE -ne 0) { throw "Failed anim_bench.exe" }

    Write-Host "`n=== Verifying Required Output Artifacts ==="
    $artifacts = @(
        'examples/out/anim/asymmetric_fixture.gltf',
        'examples/out/anim/anim_tool.exe',
        'examples/out/anim/AnimLab.exe',
        'examples/out/anim/lab_crane.png',
        'examples/out/anim/lab_walker.png',
        'examples/out/anim/lab_sleeve.png',
        'examples/out/anim/lab_contact_sheet.png',
        'examples/out/anim/path with spaces/crane raw.sanim',
        'examples/out/anim/path with spaces/crane red.sanim'
    )
    foreach ($a in $artifacts) {
        $p = Join-Path $root $a
        if (-not (Test-Path $p)) { throw "Missing artifact: $a" }
        $len = (Get-Item $p).Length
        if ($len -le 0) { throw "Empty artifact: $a" }
        Write-Host ("  OK  {0,-52} ({1,9:N0} bytes)" -f $a, $len)
    }

    Write-Host "`nALL ANIMATION 1 VERIFICATION CHECKS PASSED."
} finally {
    Pop-Location
}
