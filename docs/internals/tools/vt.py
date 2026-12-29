import sys,re,struct,json,glob,os
sys.path.insert(0,'.')
from img import *
from dem import dem
exports=None
ti=json.load(open('typeinfo.json')); ti={int(k,16):v for k,v in ti.items()}
exe=exe_mem()
units=[('exe',exe,(0x100000,0x100000+0x479604),(0x57A000,0x100000+EXE_SIZE))]
for p in sorted(glob.glob('romfs/*.cro')):
    m,d,u,cs,h,sg=cro_mem(p)
    tag=os.path.basename(p)[:-4]
    units.append((tag,m,(CB+sg[0][0],CB+sg[0][0]+sg[0][1]),(CB+sg[1][0],CB+sg[2][0]+sg[2][1])))
def is_code(a,u_):
    for (lo,hi) in [(0x100000,0x100000+0x479604),u_[2]]:
        if lo<=(a&~1)<hi: return True
    return False
vts=[]
for tag,mem,code,data in units:
    lo,hi=data
    for a in range(lo+8,hi-4,4):
        w=mem.u32(a)
        if w in ti:
            # vtable begins at a+4; offset_to_top at a-4
            ott=mem.u32(a-4)
            if ott is None or (ott not in (0,) and ott<0xFFFFF000 and ott>0x10000): continue
            start=a+4; ents=[]
            x=start
            while True:
                f=mem.u32(x)
                if f is None: break
                if mem.u32(x+4) in ti and (f==0 or f>=0xFFFFF000): break
                if len(ents)>=2 and ents[-1] and ents[-2] and f and (ents[-1]-ents[-2])==1 and (f-ents[-1])==1: ents=ents[:-2]; break
                if f==0: ents.append(0)
                elif is_code(f,(0,0,code)) and (f&~1)<0x80000000: ents.append(f)
                else: break
                x+=4
                if len(ents)>400: break
            while ents and ents[-1]==0: ents.pop()
            if not ents or ents[0]==0 or sum(1 for e in ents[:6] if e==0)>1: continue
            vts.append(dict(mod=tag,vtable=start,ti=w,cls=ti[w]['name'],ott=ott if ott<0x80000000 else ott-0x100000000,n=len(ents),entries=ents))
print(len(vts))
json.dump(vts,open('vtables.json','w'))
import collections
print(collections.Counter(v['mod'] for v in vts).most_common(5))
for v in vts:
    if 'MoveModel' in v['cls'] or v['cls'].endswith('::DataManager') or 'GameManager' in v['cls']: print(v['mod'],hex(v['vtable']),v['cls'],v['n'],v['ott'])
