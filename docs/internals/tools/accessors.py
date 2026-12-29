import sys,json,struct,re,collections
sys.path.insert(0,'.')
from sweep import *
db=json.load(open('db.json'))
vts=json.load(open('vtables.json'))
vt={v['vtable']:v['cls'] for v in vts if v['mod']=='exe' and v['ott']==0}
acc=[]
for i,a in enumerate(ex):
    end=ex[i+1] if i+1<len(ex) else 0x579604
    if end-(a&~1)>24: continue
    ins=decode_func(a,end)
    if not ins: continue
    t=[(x.mnemonic,x.op_str) for x in ins]
    # ldr rX,[pc,#n]; ldr r0,[rX]; bx lr
    if len(t)>=3 and t[0][0]=='ldr' and 'pc' in t[0][1] and t[1][0]=='ldr' and t[2][0]=='bx':
        x=ins[0]; m=re.search(r'\[pc, #(0x[0-9a-f]+|\d+)\]',x.op_str)
        if not m: continue
        off=int(m.group(1),0); base=((x.address+(4 if a&1 else 8))&~3)+off
        slot=struct.unpack_from('<I',d,base-0x100000)[0]
        if 0x5EC000<=slot<0x700000 and t[1][1].endswith(', [r0]') or (0x5EC000<=slot<0x700000):
            acc.append((a&~1,slot))
print(len(acc))
json.dump(acc,open('accessors.json','w'))
byslot=collections.defaultdict(list)
for a,s in acc: byslot[s].append(a)
print(len(byslot))
