"""Bundle the PCM prints from kit_sessions.str for offline auditioning. No synthesis here."""
import base64
import io
import json
from pathlib import Path

import numpy as np
import pyloudnorm as pyln
import scipy.signal as sig
import soundfile as sf

SR = 48000
N = 460800
meter = pyln.Meter(SR)
voices = ['reese','acid','midtempo']
stems = ['dry','processed','mix','low','body','attack','fx','drums']
audio = {}
analysis = {}
db = lambda a: 20*np.log10(max(float(a),1e-12))

def read(name):
    x, sr = sf.read(name+'.wav',dtype='float32')
    assert sr==SR and x.shape[1]==2 and np.isfinite(x).all()
    return x

def peak(x):
    return db(np.max(np.abs(sig.resample_poly(x,4,1,axis=0))))

def save(name,x):
    sf.write(name+'.wav',x,SR,subtype='PCM_24')
    assert peak(x)<-0.9
    sf.write(name+'.mp3',x,SR,compression_level=0.03)
    decoded=sf.read(name+'.mp3',dtype='float32')[0]
    assert decoded.shape==x.shape and peak(decoded)<0

for v in voices:
    raw = {k:read(v+'-'+k) for k in stems}
    residual = raw['dry']-raw['body']-raw['attack']-raw['low']
    assert np.max(np.abs(residual)) < 2e-6
    for k,x in raw.items():
        assert len(x)==N
        n = v+'-'+k
        audio[n]=x
        energy = meter.integrated_loudness(x)
        pk=peak(x)
        assert np.isfinite(energy) and pk<0
        wave = np.max(np.abs(x.reshape(384,-1)),axis=1)
        corr = np.corrcoef(x.T)[0,1]
        freq,p=sig.welch(x.T,SR,nperseg=8192,axis=-1)
        p=p.sum(0)
        edges=np.geomspace(24,18000,81)
        spec=np.histogram(freq,edges,weights=p)[0]
        spec=10*np.log10(1e-10+spec/spec.max())
        analysis[n]=dict(lufs=round(float(energy),2),peak=round(pk,2),corr=round(float(corr),3),
                         wave=np.rint(wave/wave.max()*1000).astype(int).tolist(),
                         spectrum=np.rint(spec).astype(int).tolist())
target=min([-18.0]+[a['lufs']-a['peak']-2.0 for a in analysis.values()])
print('Matched playback LUFS',target)
for kind in ['dry','processed','mix']:
    reel=[]
    for v in voices:
        n=v+'-'+kind
        x=audio[n].copy()*10**((target-analysis[n]['lufs'])/20)
        x[:120]*=np.linspace(0,1,120)[:,None]
        x[-2880:]*=np.linspace(1,0,2880)[:,None]
        reel.extend([x,np.zeros((19200,2),dtype='float32')])
    save('compare-'+kind,np.concatenate(reel))
for k in ['switch-test','bank-gallery']:
    x=read(k)
    print(k,len(x)/SR,'seconds,',meter.integrated_loudness(x),'LUFS,',peak(x),'dBTP')
    assert peak(x)<0
    sf.write(k+'.mp3',x*0.84,SR,compression_level=0.03)
    y,sr=sf.read(k+'.mp3',dtype='float32')
    assert sr==SR and y.shape==x.shape and peak(y)<0
encoded={}
for n,x in audio.items():
    b=io.BytesIO()
    sf.write(b,x,SR,format='FLAC',subtype='PCM_16')
    encoded[n]=base64.b64encode(b.getvalue()).decode('ascii')
bundle=Path(__file__).with_suffix('.html').read_text(encoding='utf8')
bundle=bundle.replace('@@ANALYSIS@@',json.dumps(analysis)).replace('@@TARGET@@',str(target))
Path('Bass Lab.html').write_text(bundle.replace('@@AUDIO@@',json.dumps(encoded)),encoding='utf8')
Path('measurements.json').write_text(json.dumps({n:{k:a[k] for k in ['lufs','peak','corr']} for n,a in analysis.items()},indent=2))
