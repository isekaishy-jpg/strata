param(
    [ValidateSet('quick','deep','reference','bench','all')]
    [string]$Mode = 'quick',
    [string]$StrataHome = ''
)
$ErrorActionPreference = 'Stop'
if (-not $StrataHome) {
    $StrataHome = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
}
$env:STRATA_HOME = $StrataHome
$compiler = Join-Path $StrataHome 'target/release/strata.exe'
if (-not (Test-Path $compiler)) { throw "Compiler not found: $compiler" }

Write-Host "=== kit.openpbr runner (mode=$Mode) ==="
& $compiler --version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Push-Location $StrataHome
try {
    $quickSuites = @(
        'tests/openpbr_core.str',
        'tests/openpbr_bsdf.str',
        'tests/openpbr_layers.str',
        'tests/openpbr_paint.str',
        'tests/openpbr_io.str'
    )
    if ($Mode -eq 'quick' -or $Mode -eq 'all') {
        foreach ($s in $quickSuites) {
            if (Test-Path $s) {
                Write-Host "--- $s (--both --no-cache) ---"
                & $compiler test $s --both --no-cache
                if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            }
        }
        if (Test-Path 'examples/openpbr_min.str') {
            Write-Host "--- examples/openpbr_min.str ---"
            & $compiler run 'examples/openpbr_min.str'
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
        if (Test-Path 'examples/openpbr_cli.str') {
            Write-Host "--- examples/openpbr_cli.str (release + debug) ---"
            & $compiler run 'examples/openpbr_cli.str'
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            & $compiler run 'examples/openpbr_cli.str' --debug
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    if ($Mode -eq 'deep' -or $Mode -eq 'all') {
        if (Test-Path 'tests/openpbr_deep.str') {
            Write-Host "--- tests/openpbr_deep.str (release and debug) ---"
            & $compiler test 'tests/openpbr_deep.str' --both --no-cache
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    if ($Mode -eq 'reference' -or $Mode -eq 'all') {
        if (Test-Path 'examples/openpbr_reference.str') {
            Write-Host "--- examples/openpbr_reference.str ---"
            & $compiler run 'examples/openpbr_reference.str'
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    if ($Mode -eq 'bench' -or $Mode -eq 'all') {
        if (Test-Path 'examples/openpbr_bench.str') {
            Write-Host "--- examples/openpbr_bench.str ---"
            & $compiler run 'examples/openpbr_bench.str'
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    Write-Host "=== kit.openpbr ($Mode) PASSED ==="
} finally {
    Pop-Location
}
