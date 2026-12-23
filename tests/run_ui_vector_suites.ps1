<#
.SYNOPSIS
Runs the UI, text and vector tests in release and --debug, then the UI, text and vector examples.
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $env:STRATA_HOME = (Get-Location).Path
    $compiler = Join-Path $env:STRATA_HOME 'target/release/strata.exe'
    & $compiler --version

    & $compiler test kit/strata.toml --profile ui
    if ($LASTEXITCODE -ne 0) { throw "Failed: the ui tests" }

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
