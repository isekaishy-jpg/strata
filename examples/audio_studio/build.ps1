# Assemble a portable Windows build from the same sources used by strata run.
[CmdletBinding()]
param([string]$OutputDirectory = (Join-Path $PSScriptRoot 'build/portable'), [switch]$Check)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$compiler = Join-Path $root 'target/release/strata.exe'
$destination = [IO.Path]::GetFullPath($OutputDirectory)
$exe = Join-Path $destination 'Strata Audio Studio.exe'
$oldHome = $env:STRATA_HOME
$env:STRATA_HOME = $root
Push-Location $root
try {
    if ($root -eq $destination) { throw 'Choose a separate package directory' }
    $synth = Join-Path $destination 'kit/synth'
    $studio = Join-Path $destination 'examples/audio_studio'
    New-Item -ItemType Directory -Force -Path $synth,$studio | Out-Null
    & $compiler build examples/audio_studio/src/main.str --gui --stack 16777216 -o $exe
    if ($LASTEXITCODE -ne 0) { throw 'Audio Studio build failed' }
    Copy-Item -LiteralPath kit/synth/factory -Recurse -Destination $synth -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'instruments') -Recurse -Destination $studio -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'projects') -Recurse -Destination $studio -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'README.md') -Destination $destination -Force
    if ($Check) {
        $process = Start-Process -FilePath $exe -WorkingDirectory $destination -WindowStyle Hidden -Wait -PassThru -ArgumentList '--smoke'
        if ($process.ExitCode -ne 0) { throw "Window check failed with exit code $($process.ExitCode)" }
    }
    Write-Output $exe
} finally {
    Pop-Location
    $env:STRATA_HOME = $oldHome
}
