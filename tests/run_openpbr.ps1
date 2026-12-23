param(
    [ValidateSet('quick','reference','bench','all')]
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
    if ($Mode -eq 'quick' -or $Mode -eq 'all') {
        & $compiler test kit/strata.toml --profile openpbr --no-cache
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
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
            & $compiler bench 'examples/openpbr_bench.str'
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    Write-Host "=== kit.openpbr ($Mode) PASSED ==="
} finally {
    Pop-Location
}
