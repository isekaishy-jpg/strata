# Verification, CLI smoke, SHA-256 manifest, and listening package builder for kit.synth & kit.music
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:STRATA_HOME = $root
$cc = Join-Path $root 'target/release/strata.exe'
$outDir = Join-Path $root 'examples/out/synth_music'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

Write-Host "=== Strata Compiler ==="
& $cc --version

Write-Host "`n=== 1. New kit.synth & kit.music suites (release + debug) ==="
Get-ChildItem (Join-Path $root 'tests') -File | Where-Object { $_.Name -match '^(synth|music).*\.str$' } | Sort-Object Name | ForEach-Object {
    Write-Host "Running $($_.Name)..."
    & $cc test $_.FullName --both --no-cache
    if ($LASTEXITCODE -ne 0) { throw "Failed $($_.Name)" }
}

Write-Host "`n=== 2. Existing baseline audio/random/physics suites (release + debug) ==="
foreach ($suite in 'audio_dsp','audio_engine','audio_codecs','audio_alloc','random','physics_p3_box3d') {
    Write-Host "Running tests/$suite.str..."
    & $cc test (Join-Path $root "tests/$suite.str") --both --no-cache
    if ($LASTEXITCODE -ne 0) { throw "Failed $suite" }
}

Write-Host "`n=== 3. Offline CLI smoke ==="
& $cc run examples/synth_cli.str -- list | Out-Host
if ($LASTEXITCODE -ne 0) { throw "CLI list failed" }
& $cc run examples/synth_cli.str -- audition GlassLead examples/out/synth_music/cli_audition_glasslead.wav | Out-Host
if ($LASTEXITCODE -ne 0) { throw "CLI audition failed" }
& $cc run examples/synth_cli.str -- generate 5555 examples/out/synth_music/cli_gen_5555.wav | Out-Host
if ($LASTEXITCODE -ne 0) { throw "CLI generate failed" }
& $cc run examples/synth_cli.str -- regen-melody 5555 8888 examples/out/synth_music/cli_gen_5555_m8888.wav | Out-Host
if ($LASTEXITCODE -ne 0) { throw "CLI regen-melody failed" }

Write-Host "`n=== 4. Generate SHA-256 MANIFEST.txt ==="
$manifestPath = Join-Path $outDir 'MANIFEST.txt'
$lines = @("# Strata kit.synth & kit.music Render Manifest", "# Generated: $(Get-Date -Format o)", "")
Get-ChildItem $outDir -File | Where-Object { $_.Name -ne 'MANIFEST.txt' -and $_.Extension -ne '.zip' } | Sort-Object Name | ForEach-Object {
    $hash = (Get-FileHash -Algorithm SHA256 -Path $_.FullName).Hash.ToLower()
    $lines += "$hash  $($_.Length)  $($_.Name)"
}
Set-Content -Path $manifestPath -Value $lines -Encoding UTF8
Write-Host "Wrote $manifestPath ($($lines.Count - 3) artifacts)"

Write-Host "`n=== 5. Build compact listening ZIP (primary mixes + editable sources + MIDI/scores) ==="
$zipPath = Join-Path $outDir 'strata_synth_music_listening.zip'
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
$packFiles = @(
    'LISTEN.md','MANIFEST.txt','synth_lab_screenshot.png',
    'soundings_full.wav','soundings_full.mid','soundings_full.sscore',
    'driftglass_90s.wav',
    'lantern_orchard_fav.wav','lantern_orchard_fav.mid','lantern_orchard_fav.sscore',
    'neon_harbour.wav','neon_harbour.mid','neon_harbour.sscore',
    'clockwork_tide.wav','clockwork_tide.mid','clockwork_tide.sscore',
    'electronic_112bpm_60s.wav','electronic_112bpm_60s.mid',
    'adaptive_mix_120s.wav',
    'harbour_soundscape_48s.wav','sfx_soundboard.wav',
    'audition_reel.wav','modular_recipes.wav'
) | ForEach-Object { Join-Path $outDir $_ } | Where-Object { Test-Path $_ }
if ($packFiles.Count -gt 0) {
    Compress-Archive -Path $packFiles -DestinationPath $zipPath -CompressionLevel Optimal
    Write-Host "Built $zipPath ($([math]::Round((Get-Item $zipPath).Length / 1MB, 2)) MB, $($packFiles.Count) files)"
}
Write-Host "`nALL SYNTH & MUSIC VERIFICATION CHECKS PASSED!"
