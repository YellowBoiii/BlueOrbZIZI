import sys,json,struct,collections,bisect
sys.path.insert(0,'.')
from xref import *
import xref
_fl=xref._fl
_exe=xref._exe
acc=json.load(open('accessors.json'))
vts=json.load(open('vtables.json'))
vt={v['vtable']:v['cls'] for v in vts if v['mod']=='exe' and v['ott']==0}
# literal words per function
fs=sorted(set(a&~1 for m,a in _fl if m=='exe'))
lit=collections.defaultdict(set)
for o in range(0,0x479604-3,4):
    w=struct.unpack_from('<I',_exe.d,o)[0]
    if w in vt or 0x5EC000<=w<0x700000:
        f=func_at('exe',o+0x100000)
        if f is not None and (o+0x100000-f)<0x3000: lit[f].add(w)
slots=sorted(set(s for a,s in acc))
out=[]
for s in slots:
    getters=[a for a,x in acc if x==s]
    users=[f for f,ws in lit.items() if s in ws]
    cls=collections.Counter()
    for f in users:
        for w in lit[f]:
            if w in vt: cls[vt[w]]+=1
    out.append((s,getters,len(users),cls.most_common(3)))
for s,g,n,c in out: print(hex(s),[hex(x) for x in g],n,c)
json.dump([(s,g,n,c) for s,g,n,c in out],open('slots.json','w'))
