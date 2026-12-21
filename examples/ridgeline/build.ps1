# Keep developer builds linked to the live project stylesheet. Stage a
# separate, self-contained copy for distribution.
param(
    [string]$Compiler = $env:STRATA_EXE,
    [switch]$DebugBuild
)

$ErrorActionPreference = 'Stop'
if (-not $Compiler) {
    $installed = Get-Command strata.exe -CommandType Application -ErrorAction SilentlyContinue
    $Compiler = if ($installed) { $installed.Source } else {
        Join-Path $HOME 'Documents\GitHub\strata\target\release\strata.exe'
    }
}
$Compiler = (Get-Command $Compiler -CommandType Application -ErrorAction Stop).Source
$configuration = if ($DebugBuild) { 'debug' } else { 'release' }
Push-Location -LiteralPath $PSScriptRoot
try {
    if ($DebugBuild) {
        & $Compiler build --debug
    } else {
        & $Compiler build
    }
    if ($LASTEXITCODE -ne 0) { throw "Strata build failed ($LASTEXITCODE)" }

    $portable = Join-Path $PSScriptRoot "build\portable\$configuration"
    New-Item -ItemType Directory -Path $portable -Force | Out-Null
    $files = @("build\$configuration\Ridgeline.exe", 'theme.css', 'ridge.ico', 'ridge.bgra', 'LICENSE')
    foreach ($file in $files) {
        Copy-Item -LiteralPath $file -Destination $portable -Force
    }
    Write-Output "Portable folder ready at $portable"
} finally {
    Pop-Location
}
