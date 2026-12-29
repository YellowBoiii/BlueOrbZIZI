import sys,re,json,glob,os,struct,collections,bisect,csv
sys.path.insert(0,'.')
from img import *
from cro import load,segs
from dem import dem
funclist=json.load(open('funclist.json'))
vts=json.load(open('vtables.json'))
ti=json.load(open('typeinfo.json')); ti={int(k,16):v for k,v in ti.items()}
db={}  # (mod,addr)->entry
for m,a in funclist: db[(m,a)]=dict(mod=m,addr=a,names=[],conf=None)
def modof(mod,a):
    """vtable entries: CRO ones are CB+off, exe plain."""
    if a>=CB: return (None,a-CB)
    return ('exe',a)
def setname(mod,a,name,conf,src):
    k=(mod,a)
    if k not in db: db[k]=dict(mod=mod,addr=a,names=[],conf=None)
    db[k]['names'].append((name,conf,src))
# 1 static exports
sd,su,scs,sh=load('romfs/static.crs'); ssg=segs(sd,su,sh)
n=0
for i in range(sh['exnn']):
    no,so=su(sh['exnoff']+i*8),su(sh['exnoff']+i*8+4)
    nm=scs(no); idx=so&0xF; off=so>>4
    a=ssg[idx][0]+off
    if idx==0:
        setname('exe',a,dem_sym:=nm,'VERIFIED static','static.crs export table (mangled: '+nm+')'); n+=1
print('static exports on text',n)
# 2 vtables
byti={}
for v in vts: byti.setdefault(v['ti'],[]).append(v)
def depth(t,seen=()):
    info=ti.get(t); 
    if not info: return 0
    return 1+max([depth(b) for b in info['bases'] if b and b not in seen]+[0])
vts.sort(key=lambda v:(depth(v['ti']),v['vtable']))
assigned=0
pure=collections.Counter()
for v in vts:
    for f in v['entries']: 
        if f: pure[(v['mod'] if f>=CB else 'exe',f)]+=1
for v in vts:
    cls=v['cls']; mod=v['mod']
    for slot,f in enumerate(v['entries']):
        if not f: continue
        m2,a=modof(mod,f)
        tm=mod if m2 is None else 'exe'
        simple=cls.split('::')[-1].split('<')[0]
        if v['ott']!=0: nm=f'{cls}::thunk_ott{v["ott"]}_slot{slot}'
        elif slot==0 and len(v['entries'])>1: nm=f'{cls}::~{simple}'
        elif slot==1 and len(v['entries'])>1 and v['entries'][1]!=v['entries'][0] and False: nm=f'{cls}::~{simple}'
        else: nm=f'{cls}::vfn_{slot}'
        # skip if function appears in many vtables of different classes (shared stub): label generic
        setname(tm,a,nm,'INFERRED','vtable slot %d of %s vtable@%s+0x%x (class name VERIFIED static from RTTI)'%(slot,cls,mod,(v['vtable']-CB) if v['vtable']>=CB else v['vtable']))
        assigned+=1
print('vtable slots',assigned)
# 3 strings: source file refs in exe literal pools
exe=exe_mem()
paths={}
for m in re.finditer(rb'[a-z]:\\home\\[\x20-\x7e]{4,}',exe.d):
    paths[BASE:=0]=0
paths={}
for m in re.finditer(rb'[A-Za-z]:\\home\\[\x20-\x7e]{4,}',exe.d):
    paths[m.start()+0x100000]=m.group().decode()
pw=set(paths)
fa=sorted(a&~1 for (md,a) in db if md=='exe')
ref=collections.defaultdict(set)
for o in range(0,0x479604-3,4):
    w=struct.unpack_from('<I',exe.d,o)[0]
    if w in pw:
        loc=o+0x100000
        i=bisect.bisect_right(fa,loc)-1
        if i>=0: ref[fa[i]].add(paths[w])
print('functions with source path refs',len(ref))
for a,s in ref.items():
    for p in s:
        base=p.split('\\')[-1].split('/')[-1]
        setname('exe',a,'ref:'+p.replace('c:\\home\\','').replace('\\','/'),'VERIFIED static','function literal pool contains source-path string (assert/log site) -> function belongs to/uses this file')
json.dump({f'{k[0]}:{k[1]:x}':v for k,v in db.items()},open('db.json','w'))
named=sum(1 for v in db.values() if v['names'])
print('db',len(db),'named',named)
