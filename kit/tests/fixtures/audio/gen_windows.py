"""Makes win_*.{m4a,wma,aac} with Windows' own transcoder: 24,000 frames of 48,000 Hz stereo whose numbers
`codec/windows.str` works out for itself. The bare AAC is the M4A's packets with a head each."""
import os
import subprocess
import tempfile
import wave
import array

here = os.path.dirname(os.path.abspath(__file__))
x = array.array("h")
for i in range(24000):  # two triangles that no codec finds hard, and that say where they are
    x.append(abs((i * 7) % 2400 - 1200) * 10 - 6000)
    x.append((abs((i * 5) % 3600 - 1800) - 900) * (i // 240) // 20)
SCRIPT = r"""
param($src,$dst)
Add-Type -AssemblyName System.Runtime.WindowsRuntime
[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime]|Out-Null
[Windows.Media.Transcoding.MediaTranscoder,Windows.Media.Transcoding,ContentType=WindowsRuntime]|Out-Null
[Windows.Media.MediaProperties.MediaEncodingProfile,Windows.Media.MediaProperties,ContentType=WindowsRuntime]|Out-Null
$m=[System.WindowsRuntimeSystemExtensions].GetMethods()|?{$_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1}
$op=($m|?{$_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'})[0]
$ap=($m|?{$_.GetParameters()[0].ParameterType.Name -eq 'IAsyncActionWithProgress`1'})[0]
function Wait-Op($t,$o){$k=$op.MakeGenericMethod($t).Invoke($null,@($o));$k.Wait(60000)|Out-Null;$k.Result}
$ac=($m|?{$_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction'})[0]
[Windows.Storage.FileProperties.MusicProperties,Windows.Storage.FileProperties,ContentType=WindowsRuntime]|Out-Null
$F=[Windows.Storage.StorageFile]
$folder=Wait-Op ([Windows.Storage.StorageFolder]) ([Windows.Storage.StorageFolder]::GetFolderFromPathAsync($dst))
$in=Wait-Op $F ($F::GetFileFromPathAsync($src))
$P=[Windows.Media.MediaProperties.MediaEncodingProfile]; $Q=[Windows.Media.MediaProperties.AudioEncodingQuality]::High
foreach($k in @(@('win_aac.m4a',$P::CreateM4a($Q)),@('win_wma.wma',$P::CreateWma($Q)),@('win_alac.m4a',$P::CreateAlac($Q)))){
 $out=Wait-Op $F ($folder.CreateFileAsync($k[0],[Windows.Storage.CreationCollisionOption]::ReplaceExisting))
 $t=New-Object Windows.Media.Transcoding.MediaTranscoder; $t.AlwaysReencode=$true
 $r=Wait-Op ([Windows.Media.Transcoding.PrepareTranscodeResult]) ($t.PrepareFileTranscodeAsync($in,$out,$k[1]))
 $x=$ap.MakeGenericMethod([double]).Invoke($null,@($r.TranscodeAsync())); $x.Wait(60000)|Out-Null
 if($k[0] -ne 'win_alac.m4a'){
  $u=Wait-Op ([Windows.Storage.FileProperties.MusicProperties]) ($out.Properties.GetMusicPropertiesAsync())
  $u.Title='Gl'+[char]252+'hwurm'; $u.Artist='Nobody'; $u.Album='Fixtures'; $u.Year=2026; $u.TrackNumber=7
  $ac.Invoke($null,@($u.SavePropertiesAsync())).Wait(60000)|Out-Null
 }
}
"""
with tempfile.TemporaryDirectory() as d:
    with wave.open(os.path.join(d, "in.wav"), "wb") as w:
        w.setnchannels(2), w.setsampwidth(2), w.setframerate(48000), w.writeframes(x.tobytes())
    with open(os.path.join(d, "make.ps1"), "w") as f:
        f.write(SCRIPT)
    subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.join(d, "make.ps1"),
                    os.path.join(d, "in.wav"), here], check=True)

m4a = os.path.join(here, "win_aac.m4a")
b = open(m4a, "rb").read().replace(b"aART", b"\xa9ART")  # what Windows calls the artist it writes as the album's
open(m4a, "wb").write(b)
u = lambda i: int.from_bytes(b[i : i + 4], "big")
z, c, r = b.find(b"stsz") + 4, b.find(b"stco") + 4, b.find(b"stsc") + 4
sizes = [u(z + 12 + 4 * i) for i in range(u(z + 8))]
runs = [(u(r + 8 + 12 * i), u(r + 12 + 12 * i)) for i in range(u(r + 4))]
out, i = bytearray(), 0
for k in range(u(c + 4)):
    at = u(c + 8 + 4 * k)
    for size in sizes[i : i + [n for first, n in runs if first <= k + 1][-1]]:
        n = size + 7
        out += bytes([0xFF, 0xF1, 0x4C, 0x80 | n >> 11, n >> 3 & 255, (n & 7) << 5 | 0x1F, 0xFC]) + b[at : at + size]
        at, i = at + size, i + 1
open(os.path.join(here, "win_aac.aac"), "wb").write(out)
