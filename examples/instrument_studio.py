"""Local instrument editor. Python hosts the UI. All audition DSP runs in Strata."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import threading
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import numpy as np
import pyloudnorm as pyln
from scipy import signal
import soundfile as sf

ROOT = Path(__file__).resolve().parents[1]
FACTORY = ROOT / "kit/synth/factory"
DEFAULT = Path.home() / "Documents/Scratch/DarkClub/InstrumentStudio"
TOKEN = secrets.token_hex(20)
LOCK = threading.Lock()
METER = pyln.Meter(48000)
FLAGS = getattr(subprocess, "CREATE_NO_WINDOW", 0)

def build(work):
    exe = work / "instrument_render.exe"
    cc = ROOT / "target/release/strata.exe"
    subprocess.run([cc, "build", "examples/instrument_render.str", "-o", exe],
                   cwd=ROOT, env=dict(os.environ, STRATA_HOME=str(ROOT)), check=True)
    return exe

def metadata(path):
    body = path.read_text(encoding="utf8")
    fields = dict(line.split("=", 1) for line in body.splitlines() if "=" in line)
    return dict(name=fields["name"], id=fields["id"], category=fields["category"],
                text=body, patches={f.name:f.read_text(encoding="utf8") for f in path.parent.glob("*.spatch")},
                assets=sorted(f.name for f in path.parent.glob("*.wav")))

def library():
    result = {}
    for kind, base in (("Factory", FACTORY), ("Saved", WORK/"Saved")):
        for path in sorted(base.rglob("instrument.sinst")):
            if path.is_symlink() or not path.resolve().is_relative_to(base.resolve()):
                continue
            key = kind + "/" + path.parent.relative_to(base).as_posix()
            result[key] = path
    return result

def invoke(folder, target, mode, root, mask, dry, bpm, band=-1):
    args = [EXE, folder, target, mode, str(root), str(mask), str(int(dry)), str(bpm), str(band)]
    result = subprocess.run(args, capture_output=True, timeout=45, creationflags=FLAGS)
    message = (result.stdout+result.stderr).decode("utf8","replace").strip()
    if result.returncode:
        raise ValueError(message[:480] or f"Render failed ({result.returncode})")
    return message

def metrics(file):
    x, sr = sf.read(file, dtype="float32")
    if sr!=48000 or x.ndim!=2 or not np.isfinite(x).all():
        raise ValueError("Invalid audio")
    peak = float(np.max(np.abs(signal.resample_poly(x,4,1,axis=0))))
    level = METER.integrated_loudness(x)
    corr = np.corrcoef(x.T)[0,1] if x.std(axis=0).min()>0 else 0
    envelope = [float(np.max(np.abs(part))) for part in np.array_split(x,550)]
    f,p = signal.welch(x.T,sr,nperseg=8192,axis=-1)
    spec = np.histogram(f,np.geomspace(22,18000,66),weights=p.sum(axis=0))[0]
    return dict(peak=round(20*np.log10(max(peak,1e-8)),2), corr=round(float(corr),3),
                lufs=round(float(level),2) if np.isfinite(level) else -90,
                wave=np.round(envelope,4).tolist(), spec=np.round(10*np.log10(1e-12+spec/max(spec.max(),1e-12)),1).tolist())

def prepare(folder, data):
    path=library()[data["key"]]
    original=metadata(path)
    for name in original["assets"]:
        f=path.parent/name
        if f.is_symlink():
            raise ValueError("A local PCM file is required")
        shutil.copyfile(f, folder/name)
    for name in original["patches"]:
        (folder/name).write_text(data["patches"][name],encoding="utf8",newline="\n")
    body=data["text"]
    if "\0" in body or len(body)>65536:
        raise ValueError("Invalid instrument text")
    if data.get("save"):
        label=data["save"].strip()
        if not re.fullmatch(r"[\w .()-]{1,60}",label) or not label.strip(". "):
            raise ValueError("Choose a short name using letters, spaces or numbers")
        uid="project."+secrets.token_hex(7)
        body=re.sub("^name=.*$","name="+label,body,flags=re.M)
        body=re.sub("^id=.*$","id="+uid,body,flags=re.M)
        score=path.parent/"audition.sscore"
        if score.is_file() and not score.is_symlink():
            text=score.read_text(encoding="utf8").replace('"'+original["id"]+'"','"'+uid+'"')
            (folder/score.name).write_text(text,encoding="utf8",newline="\n")
    (folder/"instrument.sinst").write_text(body,encoding="utf8",newline="\n")
    return metadata(folder/"instrument.sinst")

def render_request(data):
    mode=data["mode"]
    if mode not in ("riff","pulse","hold"):
        raise ValueError("Invalid phrase")
    root, mask, bpm = (int(data[n]) for n in ("root","mask","bpm"))
    if not (12<=root<=94 and 1<=mask<=15 and 50<=bpm<=220):
        raise ValueError("Check register, layers and tempo")
    with tempfile.TemporaryDirectory(dir=WORK) as temp:
        folder=Path(temp)/"patch"
        folder.mkdir()
        item=prepare(folder,data)
        if data.get("save") and (folder/"audition.sscore").exists():
            # Validate dependencies before publishing. Macro order is preserved
            # by the panel. For source edits only migrate unambiguous renames.
            original=metadata(library()[data["key"]])
            names=lambda s: re.findall(r"^macro=([^,]+),",s,flags=re.M)
            before,after=names(original["text"]),names(item["text"])
            changes={a:b for a,b in zip(before,after) if a not in after and b not in before and len(before)==len(after)}
            score=folder/"audition.sscore"
            source=score.read_text(encoding="utf8")
            source=re.sub(r"^(CONTROL +[0-9]+ +-1 +)([^ ]+)",lambda m:m[1]+changes.get(m[2],m[2]),source,flags=re.M)
            score.write_text(source,encoding="utf8",newline="\n")
            invoke(folder,Path(temp)/"validate.wav","score",root,15,False,bpm)
        target=Path(temp)/"preview.wav"
        message=invoke(folder,target,mode,root,mask,data["dry"],bpm,int(data.get("band",-1)))
        info=metrics(target)
        info["message"]=message.splitlines()[-1]
        info["resolved"]={}
        for line in message.splitlines():
            if line.startswith("param "):
                _,index,name,value=line.split()
                info["resolved"].setdefault(index,{})[name]=float(value)
        info["audio"]=base64.b64encode(target.read_bytes()).decode()
        if data.get("save"):
            dest=WORK/"Saved"/item["id"]
            dest.parent.mkdir(exist_ok=True)
            folder.rename(dest)
            info["saved"]="Saved/"+item["id"]
        return info

def gallery():
    out=WORK/"Listening"
    out.mkdir(exist_ok=True)
    analysis={}
    for key,path in library().items():
        if not key.startswith("Factory/"):
            continue
        meta=metadata(path)
        ident=meta["id"]
        root=30 if meta["category"]=="Bass" else 48
        variants=[("riff",root)]
        if meta["category"]!="Drums":
            variants.extend([("pulse",root+12),("hold",root)])
        else:
            variants.extend([("kick",36),("pulse",36)])
        for mode,note in variants:
            for dry in ([False,True] if mode=="riff" and root==30 else [False]):
                name=ident.split(".")[-1]+"-"+mode+("-dry" if dry else "")
                dest=out/(name+".wav")
                msg=invoke(path.parent,dest,mode,note,15,dry,100)
                print(name,msg.splitlines()[-1],flush=True)
                rec=metrics(dest)
                analysis[name]={k:rec[k] for k in ("lufs","peak","corr")}
                raw=float(msg.split("raw peak ")[-1].split()[0])
                analysis[name]["raw_peak"]=raw
                if not (0.00001<raw<1.0):
                    print("Check raw level before export",name,raw)
    names=["undertow-ii","etch-ii","piston-print"]
    # Equal integrated loudness with headroom for the common rhythm track.
    target=min([-21]+[r["lufs"]-r["peak"]-4 for r in analysis.values()])
    def matched(name):
        x,sr=sf.read(out/(name+".wav"))
        return x*10**((target-analysis[name]["lufs"])/20)
    for label, keys in [("Bass",names),("Library",names+["floor","afterglow","switchglass","relay-flux","cedar"])]:
        for layer in (["solo","drums","dry","octave"] if label=="Bass" else ["solo"]):
            clips=[]
            for key in keys:
                x=matched(key+("-pulse" if layer=="octave" else "-riff")+("-dry" if layer=="dry" else ""))
                if layer=="drums":
                    x+=0.78*matched("floor-riff")
                x[:144]*=np.linspace(0,1,144)[:,None]
                clips.extend([x,np.zeros((9600,2))])
            reel=np.concatenate(clips)
            peak=np.abs(signal.resample_poly(reel,4,1,axis=0)).max()
            reel*=min(1,0.82/peak)
            name=label+"-"+layer
            sf.write(out/(name+".wav"),reel,48000,subtype="PCM_24")
            sf.write(out/(name+".mp3"),reel,48000,compression_level=0.04)
            assert metrics(out/(name+".mp3"))["peak"]<0
    analysis["target"]=target
    (out/"measurements.json").write_text(json.dumps(analysis,indent=2))

class Handler(BaseHTTPRequestHandler):
    def send(self,content,kind="application/json",code=200):
        if not isinstance(content,bytes):
            content=json.dumps(content,allow_nan=False).encode()
        self.send_response(code)
        self.send_header("Content-Type",kind)
        self.send_header("Content-Length",str(len(content)))
        self.send_header("Cache-Control","no-store")
        self.send_header("X-Content-Type-Options","nosniff")
        self.end_headers()
        self.wfile.write(content)
    def local(self):
        return self.headers.get("Host")==ADDRESS and self.headers.get("Origin","http://"+ADDRESS)=="http://"+ADDRESS
    def do_GET(self):
        if not self.local():
            return self.send_error(403)
        if self.path=="/":
            return self.send(Path(__file__).with_suffix(".html").read_text(encoding="utf8").replace("@TOKEN@",TOKEN).encode(),"text/html; charset=utf-8")
        if self.path=="/library":
            return self.send(dict(items={k:metadata(p) for k,p in library().items()},controls=CONTROLS))
        if self.path=="/icon.svg":
            return self.send(b'<svg xmlns="http://www.w3.org/2000/svg"><rect width="100%" height="100%" fill="#cdff61"/></svg>',"image/svg+xml")
        self.send_error(404)
    def do_POST(self):
        if not self.local() or self.headers.get("X-Studio")!=TOKEN:
            return self.send_error(403)
        size=int(self.headers.get("Content-Length","0"))
        if not 0<size<=262144:
            return self.send_error(413)
        try:
            data=json.loads(self.rfile.read(size))
            with LOCK:
                if self.path=="/render":
                    result=render_request(data)
                elif self.path=="/backing":
                    bpm=int(data["bpm"])
                    if not 50<=bpm<=220:
                        raise ValueError("Tempo out of range")
                    mode="kick" if data["mode"]=="kick" else "riff"
                    with tempfile.TemporaryDirectory(dir=WORK) as temp:
                        file=Path(temp)/"beat.wav"
                        invoke(FACTORY/"drums/floor-kit",file,mode,36,15,False,bpm)
                        result=dict(audio=base64.b64encode(file.read_bytes()).decode(),lufs=metrics(file)["lufs"])
                else:
                    return self.send_error(404)
            self.send(result)
        except (KeyError,ValueError,TypeError,AttributeError,OSError,subprocess.SubprocessError) as ex:
            self.send(dict(error=str(ex)),code=400)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--work",type=Path,default=DEFAULT)
    parser.add_argument("--gallery",action="store_true")
    parser.add_argument("--no-browser",action="store_true")
    parser.add_argument("--port",type=int,default=0)
    opt=parser.parse_args()
    WORK=opt.work.resolve()
    WORK.mkdir(parents=True,exist_ok=True)
    EXE=build(WORK)
    if opt.gallery:
        gallery()
    else:
        CONTROLS=subprocess.check_output([EXE,"controls"],text=True,creationflags=FLAGS).splitlines()
        with ThreadingHTTPServer(("127.0.0.1",opt.port),Handler) as service:
            ADDRESS="127.0.0.1:"+str(service.server_port)
            print("http://"+ADDRESS,flush=True)
            if not opt.no_browser:
                webbrowser.open("http://"+ADDRESS)
            service.serve_forever()
