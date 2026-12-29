import sys,re,json,glob,os,struct,collections,bisect
sys.path.insert(0,'.')
from img import *
db=json.load(open('db.json'))
vts=json.load(open('vtables.json'))
ti=json.load(open('typeinfo.json')); ti={int(k,16):v for k,v in ti.items()}
def depth(t):
    info=ti.get(t); 
    return 1+max([depth(b) for b in info['bases'] if b]+[0]) if info else 0
# vtable start -> list
vstart=collections.defaultdict(list)
for v in vts:
    if v['ott']==0: vstart[v['vtable']].append(v)
# per unit function starts
fl=json.load(open('funclist.json'))
starts=collections.defaultdict(list)
for m,a in fl: starts[m].append(a&~1)
for m in starts: starts[m].sort()
units=[('exe',exe_mem(),0x100000,0x479604)]
import glob
for p in sorted(glob.glob('romfs/*.cro')):
    m,d,u,cs,h,sg=cro_mem(p); tag=os.path.basename(p)[:-4]
    units.append((tag,m,CB+sg[0][0],sg[0][1]))
added=0
for tag,mem,lo,sz in units:
    refs=collections.defaultdict(set)
    for o in range(0,sz-3,4):
        w=mem.u32(lo+o)
        if w in vstart:
            loc=lo+o-(CB if lo>=CB else 0)
            i=bisect.bisect_right(starts[tag],loc)-1
            if i>=0: refs[starts[tag][i]].update(id(x) for x in vstart[w]); refs[starts[tag][i]].add(w)
    # redo properly
    refs=collections.defaultdict(list)
    for o in range(0,sz-3,4):
        w=mem.u32(lo+o)
        if w in vstart:
            loc=lo+o-(CB if lo>=CB else 0)
            i=bisect.bisect_right(starts[tag],loc)-1
            if i>=0 and loc-starts[tag][i]<0x2000: refs[starts[tag][i]].extend(vstart[w])
    for f,vl in refs.items():
        best=max(vl,key=lambda v:depth(v['ti']))
        cls=best['cls']; simple=cls.split('::')[-1].split('<')[0]
        # find matching db key (thumb bit unknown)
        for tb in (0,1):
            k=f'{tag}:{f|tb:x}'
            if k in db:
                db[k]['names'].append((f'{cls}::{simple}[ctor?]','INFERRED','function stores vtable pointer of '+cls+' (literal pool reference to vtable start); ctor, dtor or factory; RTTI class VERIFIED static'+('; also refs '+str(len(set(v['cls'] for v in vl)))+' classes' if len(set(v['cls'] for v in vl))>1 else '')))
                added+=1
print('ctor-like',added)
json.dump(db,open('db.json','w'))
