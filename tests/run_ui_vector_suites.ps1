<#
.SYNOPSIS
Runs all 11 baseline UI/text suites + all 7 new game UI & vector suites in release and --debug,
plus all UI/text/vector examples.
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $env:STRATA_HOME = (Get-Location).Path
    $compiler = Join-Path $env:STRATA_HOME 'target/release/strata.exe'
    & $compiler --version

    $suites = @(
        # 11 baseline suites
        'ui','ui_draw','font','glyph','grapheme','atlas','runs','paragraph','text_edit','textarea','label',
        # 8 new game UI, vector & Slug suites
        'vector_core','vector_svg','vector_ext','ui_layout','ui_interaction','text_game','ui_authoring','slug'
    )

    foreach ($suite in $suites) {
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

    $examples = @(
        'examples/ui_panel.str',
        'examples/hud_label.str',
        'examples/vector_contact_sheet.str',
        'examples/ui_hud_fixture.str',
        'examples/ui_showcase.str',
        'examples/slug_preview.str'
    )
    foreach ($ex in $examples) {
        $lines = & $compiler run $ex 2>&1
        if ($LASTEXITCODE -ne 0) {
            $lines | Select-Object -Last 15
            throw "$ex failed"
        }
        Write-Output "example $ex OK"
    }
} finally {
    Pop-Location
}
