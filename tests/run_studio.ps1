# Execute from either checkout. Rendering and game integration are opt-in.
param([string]$OutputDirectory, [string]$Strata3D)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$compiler = Join-Path $root 'target/release/strata.exe'
$previousHome = $env:STRATA_HOME
$env:STRATA_HOME = $root
function Invoke-StudioCheck([string[]]$Arguments) {
    & $compiler @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Strata command failed $Arguments" }
}
Push-Location $root
try {
    foreach ($suite in 'performer','audio_expression','audio_continuity','audio_transitions','studio_projects','instruments','synth_contracts','synth_svf_rate','synth_motion','synth_studio','synth_club',
        'synth_phase1','synth_checkpoint_b','synth_bench_nonmidi','audio3_pass0_regressions',
        'audio3_mixer_instruments','cyber_synth_test','music_core','music_adaptive_sfx',
        'audio_dsp','audio_resample','audio_alloc','audio_resource') {
        Write-Output "Checking $suite"
        Invoke-StudioCheck @('test', "tests/$suite.str", '--both', '--no-cache')
    }
    # Exercise endpoint scheduling, device recovery and mixer races without
    # playing tones on the user's speakers or opening any capture device.
    Invoke-StudioCheck @('test', 'tests/audio_engine.str', 'engine with a device', '--both', '--no-cache')
    Invoke-StudioCheck @('test', 'tests/audio_device.str', 'null backend', '--both', '--no-cache')
    Invoke-StudioCheck @('test', 'tests/audio_graph.str', '--both', '--no-cache')
    foreach ($file in 'performer_assets','audio_studio/src/main','audio_studio/assets','audio_studio/profile','instrument_render','instrument_assets','synth_lab','kit_sessions','audio3_black_relay','cyber_neon_acid','cyber_chrome_alley') {
        Invoke-StudioCheck @('check', "examples/$file.str")
    }
    Invoke-StudioCheck @('run','examples/kit_bench.str')
    Invoke-StudioCheck @('run','examples/instrument_bench.str')
    if ($Strata3D) {
        Push-Location $Strata3D
        try {
            foreach ($file in 'music_checks','audio_checks') {
                Invoke-StudioCheck @('test',"tools/src/$file.str",'--both','--no-cache')
            }
        } finally { Pop-Location }
    }
    if ($OutputDirectory) {
        New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
        Push-Location $OutputDirectory
        try {
            Invoke-StudioCheck @('run', (Join-Path $root 'examples/kit_sessions.str'))
            python (Join-Path $root 'examples/kit_lab.py')
            if ($LASTEXITCODE -ne 0) { throw 'Audition packaging failed' }
        } finally { Pop-Location }
    }
} finally {
    Pop-Location
    $env:STRATA_HOME = $previousHome
}
