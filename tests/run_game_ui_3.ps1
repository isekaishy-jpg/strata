<#
.SYNOPSIS
Complete non-interactive verification runner for Game UI 3:
- Runs workbench typecheck
- Runs the 19-suite baseline runner (including Slug) in release & --debug
- Runs all 4 new Game UI 3 suites (`ui_runtime`, `ui_controls_rt`, `ui_virtual`, `ui_stress`) in release & --debug
- Runs all 8 Game UI 3 examples & benchmarks
- Verifies all expected rendered PNG artifacts exist under `examples/out/game_ui_3/`
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $env:STRATA_HOME = (Get-Location).Path
    $compiler = Join-Path $env:STRATA_HOME 'target/release/strata.exe'
    & $compiler --version
    & $compiler check kit/ui/workbench.str
    if ($LASTEXITCODE -ne 0) { throw "workbench check failed" }

    # 1. Baseline 19-suite runner (release & --debug + 6 baseline examples)
    & powershell -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'run_ui_vector_suites.ps1')
    if ($LASTEXITCODE -ne 0) { throw "baseline runner failed" }

    # 2. New Game UI 3 test suites (release & --debug)
    $new_suites = @('ui_runtime','ui_controls_rt','ui_virtual','ui_stress')
    foreach ($suite in $new_suites) {
        foreach ($flags in @('release','debug')) {
            $params = @('test', "tests/$suite.str")
            if ($flags -eq 'debug') { $params += '--debug' }
            $lines = & $compiler @params 2>&1
            if ($LASTEXITCODE -ne 0) {
                $lines | Select-Object -Last 15
                throw "$suite $flags failed"
            }
            Write-Output "$suite $flags $($lines[-1])"
        }
    }

    # 3. Game UI 3 examples, applications, benchmarks & Codex handoff fixture
    $apps = @(
        'examples/ui_runtime_min.str',
        'examples/ui_control_gallery.str',
        'examples/app_settings.str',
        'examples/app_inventory.str',
        'examples/app_editor.str',
        'examples/ui_gameplay_hud.str',
        'examples/ui_bench_v3.str',
        'examples/ui_codex_fixture.str'
    )
    foreach ($app in $apps) {
        $lines = & $compiler run $app 2>&1
        if ($LASTEXITCODE -ne 0) {
            $lines | Select-Object -Last 15
            throw "$app failed"
        }
        Write-Output "app $app OK"
        if ($app -eq 'examples/ui_bench_v3.str') {
            $lines | Out-File -FilePath (Join-Path $root 'examples/out/game_ui_3/bench_v3.txt') -Encoding utf8
            $lines | ForEach-Object { Write-Output "  $_" }
        }
    }

    # 4. Verify all expected rendered PNG artifacts exist and are non-empty
    $expected_pngs = @(
        'examples/out/game_ui_3/runtime_min_frame1.png',
        'examples/out/game_ui_3/runtime_min_frame2.png',
        'examples/out/game_ui_3/control_gallery.png',
        'examples/out/game_ui_3/app_a_hud.png',
        'examples/out/game_ui_3/app_a_settings.png',
        'examples/out/game_ui_3/app_a_confirm.png',
        'examples/out/game_ui_3/app_b_inventory_before.png',
        'examples/out/game_ui_3/app_b_inventory_after.png',
        'examples/out/game_ui_3/app_c_editor.png',
        'examples/out/game_ui_3/hud_normal.png',
        'examples/out/game_ui_3/hud_large_text.png',
        'examples/out/game_ui_3/codex_handoff_fixture.png',
        'examples/out/game_ui_3/bench_v3.txt'
    )
    foreach ($p in $expected_pngs) {
        $full = Join-Path $root $p
        if (-not (Test-Path $full) -or ((Get-Item $full).Length -le 0)) {
            throw "Missing or empty expected artifact: $p"
        }
    }
    Write-Output "ALL GAME UI 3 SUITES, APPS, BENCHMARKS & $($expected_pngs.Count) ARTIFACTS VERIFIED OK."
} finally {
    Pop-Location
}
