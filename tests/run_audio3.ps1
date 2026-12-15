# Audio 3 Complete Verification, Montage, SHA-256 Manifest & Audio3-listening.zip Builder
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:STRATA_HOME = $root
$cc = Join-Path $root 'target/release/strata.exe'
$outDir = Join-Path $root 'examples/out/audio3'

Write-Host "=== 1. Run Audio 3 Pass 0 & Pass 1 regression suites (release + debug) ==="
foreach ($s in 'audio3_pass0_regressions','audio3_mixer_instruments','synth_phase1','synth_checkpoint_b','synth_bench_nonmidi','music_core','music_adaptive_sfx') {
    Write-Host "Testing tests/$s.str..."
    & $cc test (Join-Path $root "tests/$s.str") --both --no-cache
    if ($LASTEXITCODE -ne 0) { throw "Failed $s" }
}

Write-Host "`n=== 2. Build 70-second Highlight Montage ==="
& $cc run examples/audio3_montage.str
if ($LASTEXITCODE -ne 0) { throw "Montage failed" }

Write-Host "`n=== 3. Generate SHA-256 MANIFEST.txt ==="
$manifestPath = Join-Path $outDir 'MANIFEST.txt'
$lines = @("# Strata Audio 3 Render & Project Manifest", "# Compiler: $(& $cc --version)", "# Generated: $(Get-Date -Format o)", "")
Get-ChildItem $outDir -Recurse -File | Where-Object { $_.Name -ne 'MANIFEST.txt' -and $_.Extension -ne '.zip' } | Sort-Object FullName | ForEach-Object {
    $rel = $_.FullName.Substring($outDir.Length + 1).Replace('\', '/')
    $hash = (Get-FileHash -Algorithm SHA256 -Path $_.FullName).Hash.ToLower()
    $lines += "$hash  $($_.Length)  $rel"
}
Set-Content -Path $manifestPath -Value $lines -Encoding UTF8
Write-Host "Wrote $manifestPath ($($lines.Count - 4) artifacts)"

Write-Host "`n=== 4. Build Audio3-listening.zip ==="
$zipPath = Join-Path $outDir 'Audio3-listening.zip'
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
$packRel = @(
    'LISTEN.md','PROGRESS.md','MANIFEST.txt','mixer_console_screenshot.png',
    'audio3_montage_70s.wav',
    'black_relay_master.wav','black_relay_loop_16bar.wav','black_relay_ab_dry.wav','black_relay_ab_ducked.wav',
    'last_ferry_master.wav','last_ferry_piano_solo.wav','last_ferry_explore_loop.wav','last_ferry_sting.wav',
    'sunshower_master.wav','sunshower_loop_16bar.wav','sunshower_underscore.wav','sunshower_break_source.wav','sunshower_break_sliced.wav',
    'starlight_overdrive_master.wav','glass_cathedral_master.wav',
    'audio3_game_mix_60s.wav','mixer_console_replay.wav',
    'sfx/terminal_sfx_reel.wav','sfx/pogo_route_proof.wav',
    'projects/black_relay.sscore','projects/black_relay.mid',
    'projects/last_ferry.sscore','projects/last_ferry.mid',
    'projects/sunshower.sscore','projects/sunshower.mid',
    'projects/starlight_overdrive.sscore','projects/starlight_overdrive.mid',
    'projects/glass_cathedral.sscore','projects/glass_cathedral.mid'
)
$packFiles = $packRel | ForEach-Object { Join-Path $outDir $_ } | Where-Object { Test-Path $_ }
if ($packFiles.Count -gt 0) {
    Compress-Archive -Path $packFiles -DestinationPath $zipPath -CompressionLevel Optimal
    Write-Host "Built $zipPath ($([math]::Round((Get-Item $zipPath).Length / 1MB, 2)) MB, $($packFiles.Count) files)"
}
Write-Host "`nALL AUDIO 3 CHECKS & PACKAGING PASSED!"
