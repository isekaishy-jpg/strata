"""How far `kit.anim` is from the glTF specification on real files: each `.glb` under a folder is loaded, posed and skinned by the
kit (`anim_files.str`) and here, by numpy and the letter of the specification with nothing of the kit's, and the two are compared.
From the repository's folder:

    python tests/measure/anim_files.py <folder or file> [strata.exe] [millimetres]

It ends with 1 if a file is refused, or a joint or a point is further off than so many millimetres, 1.5 if not said."""
import concurrent.futures, glob, json, os, struct, subprocess, sys, tempfile
import numpy as np

np.seterr(all="ignore")
CT={5120:np.int8,5121:np.uint8,5122:np.int16,5123:np.uint16,5125:np.uint32,5126:np.float32}; N={"SCALAR":1,"VEC2":2,"VEC3":3,"VEC4":4,"MAT4":16}
def compare(glb, binf, txt, say):
    worst_all = 0.0
    b=open(glb,"rb").read(); n=struct.unpack("<I",b[12:16])[0]; j=json.loads(b[20:20+n]); data=b[28+n:]
    memo={}
    def acc(i):
        if i in memo: return memo[i]
        a=j["accessors"][i]; v=j["bufferViews"][a["bufferView"]]; t=np.dtype(CT[a["componentType"]]); w=N[a["type"]]
        off=v.get("byteOffset",0)+a.get("byteOffset",0); st=v.get("byteStride",0) or t.itemsize*w
        assert "sparse" not in a
        raw=np.frombuffer(data,np.uint8,count=st*(a["count"]-1)+t.itemsize*w,offset=off)
        r=np.lib.stride_tricks.as_strided(raw,(a["count"],t.itemsize*w),(st,1)).copy().view(t).reshape(a["count"],w)
        if a.get("normalized"): r=np.maximum(r/float(np.iinfo(t).max),-1)
        memo[i]=r.astype(np.float64); return memo[i]
    nodes=j["nodes"]; par=[-1]*len(nodes)
    for i,x in enumerate(nodes):
        for c in x.get("children",[]): par[c]=i
    order=[]; 
    def walk(i):
        order.append(i)
        for c in nodes[i].get("children",[]): walk(c)
    for i in range(len(nodes)):
        if par[i]<0: walk(i)
    def slerp(a,b,k):
        d=float(np.dot(a,b))
        if d<0: b=-b; d=-d
        if d>0.99999999: r=a+(b-a)*k
        else:
            th=np.arccos(min(d,1)); r=(np.sin((1-k)*th)*a+np.sin(k*th)*b)/np.sin(th)
        return r/np.linalg.norm(r)
    def value(s,path,t):
        T=acc(s["input"])[:,0]; V=acc(s["output"]); m=s.get("interpolation","LINEAR")
        if m=="CUBICSPLINE": raise Exception("cubic")
        if t<=T[0]: return V[0]
        if t>=T[-1]: return V[-1]
        i=int(np.searchsorted(T,t,side="right"))-1; k=(t-T[i])/(T[i+1]-T[i])
        if m=="STEP": return V[i]
        return slerp(V[i],V[i+1],k) if path=="rotation" else V[i]+(V[i+1]-V[i])*k
    def pose(a,t):
        T=[np.array(x.get("translation",[0,0,0]),float) for x in nodes]; R=[np.array(x.get("rotation",[0,0,0,1]),float) for x in nodes]; Sc=[np.array(x.get("scale",[1,1,1]),float) for x in nodes]
        if a is not None:
            for c in a["channels"]:
                q=c["target"]; v=value(a["samplers"][c["sampler"]],q["path"],t)
                {"translation":T,"rotation":R,"scale":Sc}[q["path"]][q["node"]]=v
        G=[None]*len(nodes)
        for i in order:
            x,y,z,w=R[i]/np.linalg.norm(R[i]); M=np.eye(4)
            M[:3,:3]=np.array([[1-2*(y*y+z*z),2*(x*y-z*w),2*(x*z+y*w)],[2*(x*y+z*w),1-2*(x*x+z*z),2*(y*z-x*w)],[2*(x*z-y*w),2*(y*z+x*w),1-2*(x*x+y*y)]])*Sc[i]
            M[:3,3]=T[i]; G[i]=M if par[i]<0 else G[par[i]]@M
        return G
    out=np.fromfile(binf,np.float32).astype(np.float64); L=open(txt,encoding="utf-8",errors="replace").read().split("\n")
    nn,nc=map(int,L[0].split()); at=[tuple(map(int,l.split())) for l in L[1:1+nn]]; cl=[l.split("|",3) for l in L[1+nn:1+nn+nc]]; ms=[l.split() for l in L[1+nn+nc:] if l.startswith("mesh")]
    anims=j.get("animations",[]); say(" rigs' joints",cl[0][1] if cl else 0,"clips",nc,"animations",len(anims))
    o=0; worst=[]; bad=0
    names=[a.get("name") for a in anims]
    for k,(which,cnt,frames,name) in enumerate(cl):
        a=anims[k]; cnt=int(cnt); 
        if a.get("name")!=name and k<3: say("  name",repr(a.get("name")),repr(name))
        for q in range(5):
            t=out[o]; o+=1; M=out[o:o+cnt*12].reshape(cnt,4,3); o+=cnt*12
            G=pose(a,t)
            for i in range(nn):
                r,jt,_=at[i]
                if r==int(which) and at[i][2]==1:
                    d=np.linalg.norm(G[i][:3,3]-M[jt][3]); e=np.abs(G[i][:3,:3].T-M[jt][:3]).max()
                    worst.append((d*1000,e,name,round(t,3),nodes[i].get("name"),int(frames)))
    if worst:
        worst.sort(key=lambda x:-x[0]); d=np.array([w[0] for w in worst]); say("  joints: places mm: median %.4f  99%% %.3f  worst %.3f of %d"%(np.median(d),np.percentile(d,99),d[0],len(d)))
        seen=set()
        for w in worst:
            if w[2] in seen: continue
            seen.add(w[2]); say("    ",["%.3f mm"%w[0],"%.4f"%w[1]]+list(w[2:])); 
            if len(seen)>=5: break
        worst_all = float(d[0])
    md=[]
    # The kit counts parts of meshes in the order of the nodes that show them.
    parts=[(n,q) for n,x in enumerate(nodes) if "mesh" in x for q in j["meshes"][x["mesh"]]["primitives"] if q.get("mode",4) in (4,5,6)]
    if parts and ms: say("  parts: kit",int(ms[-1][1])+1,"file",len(parts))
    for m in ms:
        i,node,cnt=int(m[1]),int(m[2]),int(m[3]); assert parts[i][0]==node; s=j["skins"][nodes[node]["skin"]]
        P=[];W=[]
        for p in [parts[i][1]]:
            A=p["attributes"]; x=acc(A["POSITION"]); w=acc(A["WEIGHTS_0"]); w=w/w.sum(1,keepdims=True); P.append((x,acc(A["JOINTS_0"]).astype(int),w))
        same=sum(len(x[0]) for x in P)==cnt
        x=np.concatenate([p[0] for p in P]); jn=np.concatenate([p[1] for p in P]); w=np.concatenate([p[2] for p in P])
        ib=acc(s["inverseBindMatrices"]).reshape(-1,4,4).transpose(0,2,1); pick=np.arange(0,cnt,97)
        for k in range(nc):
            if k%25: continue
            got=out[o:o+len(pick)*3].reshape(-1,3); o+=len(pick)*3
            if not same: continue
            a=anims[k]; long=max(acc(q["input"])[-1,0] for q in a["samplers"]); G=pose(a,long*0.37)
            J=np.array([G[s["joints"][q]]@ib[q] for q in range(len(ib))])
            h=np.c_[x[pick],np.ones(len(pick))]; v=np.einsum("pk,pkab,pb->pa",w[pick],J[jn[pick]],h)[:,:3]
            d=np.linalg.norm(v-got,axis=1)*1000; md.append((d.max(),i,cl[k][3],int(pick[d.argmax()])))
        if not same: say("  mesh",i,"points",cnt,"file",len(x))
    if md:
        md.sort(reverse=True)
        worst_all = max(worst_all, float(md[0][0]))
        say("  skinned points: worst %.3f mm, part %d in '%s', of %d parts bent" % (md[0][0], md[0][1], md[0][2], len(md)))
    assert o == len(out), "not all the numbers were read"
    return worst_all


def one(job):
    exe, path, folder, number = job
    lines = ["== " + os.path.basename(path)]
    out, names = os.path.join(folder, "%d.bin" % number), os.path.join(folder, "%d.txt" % number)
    ran = subprocess.run([exe, path, out, names], capture_output=True, text=True, encoding="utf-8", errors="replace")
    lines += ran.stdout.rstrip().split("\n")
    if ran.returncode != 0:
        return lines + ["  REFUSED, %d" % ran.returncode], float("inf")
    if os.path.getsize(out) == 0:
        return lines + ["  nothing to pose"], 0.0
    off = compare(path, out, names, lambda *a: lines.append(" ".join(str(x) for x in a)))
    os.remove(out)
    return lines, off


if __name__ == "__main__":
    where = sys.argv[1]
    strata = sys.argv[2] if len(sys.argv) > 2 else "strata"
    most = float(sys.argv[3]) if len(sys.argv) > 3 else 1.5
    files = [where] if os.path.isfile(where) else sorted(glob.glob(os.path.join(glob.escape(where), "**", "*.glb"), recursive=True))
    wrong = 0
    with tempfile.TemporaryDirectory() as folder:
        exe = os.path.join(folder, "anim_files.exe")
        subprocess.run([strata, "build", "tests/measure/anim_files.str", "-o", exe], check=True, stdout=subprocess.DEVNULL)
        with concurrent.futures.ProcessPoolExecutor(4) as pool:
            for lines, off in pool.map(one, [(exe, f, folder, i) for i, f in enumerate(files)]):
                print("\n".join(lines), flush=True)
                wrong += off > most
    print("%d files, %d further off than %.2f mm" % (len(files), wrong, most))
    sys.exit(1 if wrong else 0)
